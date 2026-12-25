//! Playback engine.
//!
//! A decode thread fills a lock-free ring buffer that the device callback drains. Consecutive
//! tracks go into the same ring, so transitions are gapless; the count of frames actually
//! played tells which track is audible.

use crate::dsp::{Equalizer, Resampler, Tap};
use anyhow::{Context as _, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use parking_lot::Mutex;
use ringbuf::{HeapCons, HeapProd, HeapRb, traits::*};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::units::{Time, TimeBase};

pub type Frame = [f32; 2];

/// Something to play. `id` is chosen by the caller and comes back in events.
#[derive(Clone, Debug)]
pub struct Source {
    pub id: u64,
    pub path: PathBuf,
    pub gain: f32,
}

pub enum Command {
    Play(Source, f64),
    /// Reply to [`Event::NeedNext`]; `None` lets playback run out.
    Next(Option<Source>),
    Pause(bool),
    Stop,
    Device(Option<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The track has become audible.
    Started(u64),
    /// The track is fully decoded; the engine wants its successor.
    NeedNext(u64),
    /// The track could not be opened; nothing of it was played.
    Failed(u64, String),
    /// Decoding broke off part-way. `NeedNext` follows.
    Damaged(u64, String),
    Finished,
    Output(String),
}

pub struct Shared {
    volume: AtomicU32,
    paused: AtomicBool,
    flush: AtomicBool,
    played: AtomicU64,
    broken: AtomicBool,
    eq: Mutex<[f32; 10]>,
    eq_version: AtomicU32,
    pub tap: Tap,
    pub rate: AtomicU32,
    position: AtomicU64,
    #[cfg(test)]
    capture: Mutex<Vec<Frame>>,
}

impl Shared {
    fn new() -> Self {
        Shared {
            volume: AtomicU32::new(1f32.to_bits()),
            paused: AtomicBool::new(false),
            flush: AtomicBool::new(false),
            played: AtomicU64::new(0),
            broken: AtomicBool::new(false),
            eq: Mutex::new([0.0; 10]),
            eq_version: AtomicU32::new(1),
            tap: Tap::default(),
            rate: AtomicU32::new(48000),
            position: AtomicU64::new(0),
            #[cfg(test)]
            capture: Default::default(),
        }
    }
}

/// Handle used by the UI thread.
pub struct Engine {
    tx: Sender<Command>,
    pub events: Receiver<Event>,
    pub shared: Arc<Shared>,
}

impl Engine {
    pub fn start(device: Option<String>) -> Self {
        let (tx, commands) = channel();
        let (events_tx, events) = channel();
        let shared = Arc::new(Shared::new());
        let s = shared.clone();
        std::thread::Builder::new()
            .name("decoder".into())
            .spawn(move || Worker::new(commands, events_tx, s, device).run())
            .expect("cannot start the decoder thread");
        Engine { tx, events, shared }
    }

    pub fn send(&self, c: Command) {
        self.tx.send(c).ok();
    }

    pub fn position(&self) -> f64 {
        f64::from_bits(self.shared.position.load(Relaxed))
    }

    pub fn set_volume_db(&self, db: f32) {
        let v = if db <= -60.0 { 0.0 } else { 10f32.powf(db / 20.0) };
        self.shared.volume.store(v.to_bits(), Relaxed);
    }

    pub fn set_eq(&self, gains: [f32; 10]) {
        *self.shared.eq.lock() = gains;
        self.shared.eq_version.fetch_add(1, Release);
    }
}

pub fn output_devices() -> Vec<String> {
    let Ok(devices) = cpal::default_host().output_devices() else {
        return Vec::new();
    };
    let mut names: Vec<String> = devices.filter_map(|d| device_name(&d)).collect();
    names.sort();
    names.dedup();
    names
}

fn device_name(d: &cpal::Device) -> Option<String> {
    d.description().ok().map(|d| d.name().to_owned())
}

/// Runs in the device callback: no allocation and no blocking.
struct Renderer {
    ring: HeapCons<Frame>,
    shared: Arc<Shared>,
    eq: Equalizer,
    eq_version: u32,
    rate: f32,
    fade: f32,
}

impl Renderer {
    fn render(&mut self, mut write: impl FnMut(Frame) -> bool) {
        let s = self.shared.clone();
        if s.flush.load(Acquire) {
            self.ring.clear();
            self.fade = 0.0;
            s.played.store(0, Relaxed);
            s.flush.store(false, Release);
        }
        let version = s.eq_version.load(Acquire);
        if version != self.eq_version
            && let Some(gains) = s.eq.try_lock()
        {
            self.eq.set(&gains, self.rate);
            self.eq_version = version;
        }
        let volume = f32::from_bits(s.volume.load(Relaxed));
        let paused = s.paused.load(Relaxed);
        // About 5 ms, enough to keep pause and seek free of clicks.
        let step = 1.0 / (0.005 * self.rate);
        let mut played = 0;
        loop {
            self.fade = (self.fade + if paused { -step } else { step }).clamp(0.0, 1.0);
            let mut frame = [0.0; 2];
            if self.fade > 0.0
                && let Some(f) = self.ring.try_pop()
            {
                frame = f;
                played += 1;
                self.eq.run(&mut frame);
                #[cfg(test)]
                s.capture.lock().push(frame);
            }
            s.tap.push((frame[0] + frame[1]) * 0.5 * self.fade);
            let g = volume * self.fade;
            if !write([(frame[0] * g).clamp(-1.0, 1.0), (frame[1] * g).clamp(-1.0, 1.0)]) {
                break;
            }
        }
        s.played.fetch_add(played, Release);
    }
}

enum Output {
    Device { _stream: cpal::Stream },
    /// Keeps time without a sound card, so the player still works.
    Null { stop: Arc<AtomicBool> },
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Output::Null { stop } = self {
            stop.store(true, Relaxed);
        }
    }
}

fn open_device(name: Option<&str>, shared: &Arc<Shared>) -> Result<(Output, HeapProd<Frame>, u32, String)> {
    let host = cpal::default_host();
    let device = match name {
        Some(n) => host
            .output_devices()?
            .find(|d| device_name(d).as_deref() == Some(n))
            .with_context(|| format!("output device “{n}” not found"))?,
        None => host.default_output_device().context("no output device")?,
    };
    let supported = device.default_output_config()?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let (tx, rx) = ring(config.sample_rate);
    let r = renderer(rx, shared, config.sample_rate);
    let rate = config.sample_rate;
    let stream = match format {
        SampleFormat::F32 => stream::<f32>(&device, config, r),
        SampleFormat::I16 => stream::<i16>(&device, config, r),
        SampleFormat::I32 => stream::<i32>(&device, config, r),
        SampleFormat::U16 => stream::<u16>(&device, config, r),
        SampleFormat::U8 => stream::<u8>(&device, config, r),
        SampleFormat::F64 => stream::<f64>(&device, config, r),
        f => Err(anyhow!("unsupported device sample format {f}")),
    }?;
    stream.play()?;
    let label = device_name(&device).unwrap_or_else(|| "Default device".into());
    Ok((Output::Device { _stream: stream }, tx, rate, label))
}

fn stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut r: Renderer,
) -> Result<cpal::Stream> {
    let channels = config.channels as usize;
    let shared = r.shared.clone();
    Ok(device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            if data.is_empty() {
                return;
            }
            let last = data.len().div_ceil(channels) - 1;
            let mut out = data.chunks_mut(channels).enumerate();
            r.render(|f| {
                let Some((i, chunk)) = out.next() else { return false };
                if chunk.len() == 1 {
                    chunk[0] = T::from_sample((f[0] + f[1]) * 0.5);
                } else {
                    chunk.fill(T::from_sample(0.0));
                    chunk[0] = T::from_sample(f[0]);
                    chunk[1] = T::from_sample(f[1]);
                }
                i < last
            });
        },
        move |e: cpal::Error| match e.kind() {
            cpal::ErrorKind::Xrun
            | cpal::ErrorKind::RealtimeDenied
            | cpal::ErrorKind::DeviceChanged => {}
            _ => shared.broken.store(true, Relaxed),
        },
        None,
    )?)
}

fn ring(rate: u32) -> (HeapProd<Frame>, HeapCons<Frame>) {
    HeapRb::<Frame>::new(rate as usize * 7 / 10).split()
}

fn renderer(ring: HeapCons<Frame>, shared: &Arc<Shared>, rate: u32) -> Renderer {
    Renderer {
        ring,
        shared: shared.clone(),
        eq: Equalizer::default(),
        eq_version: 0,
        rate: rate as f32,
        fade: 0.0,
    }
}

fn open_null(shared: &Arc<Shared>) -> (Output, HeapProd<Frame>, u32) {
    let rate = 48000;
    let (tx, rx) = ring(rate);
    let mut r = renderer(rx, shared, rate);
    let stop = Arc::new(AtomicBool::new(false));
    let quit = stop.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut done = 0u64;
        while !quit.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            let due = (start.elapsed().as_secs_f64() * rate as f64) as u64;
            let mut n = due - done;
            done = due;
            if n > 0 {
                r.render(|_| {
                    n -= 1;
                    n > 0
                });
            }
        }
    });
    (Output::Null { stop }, tx, rate)
}

pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    base: Option<TimeBase>,
    pub rate: u32,
    skip: usize,
    scratch: Vec<f32>,
}

impl Decoder {
    pub fn open(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path)?;
        let mut hint = Hint::new();
        if let Some(e) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(e);
        }
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                MediaSourceStream::new(Box::new(file), Default::default()),
                FormatOptions::default(),
                Default::default(),
            )
            .map_err(|e| anyhow!("unrecognised format ({e})"))?;
        let track = format.default_track(TrackType::Audio).context("no audio track")?;
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).context("unknown codec")?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|e| anyhow!("unsupported codec ({e})"))?;
        let (track, base) = (track.id, track.time_base);
        let rate = params.sample_rate.unwrap_or(0);
        let mut d = Decoder { format, decoder, track, base, rate, skip: 0, scratch: Vec::new() };
        if d.rate == 0 {
            // Some containers only reveal the rate once a packet has been decoded.
            d.next(&mut Vec::new())?;
            d.seek(0.0)?;
        }
        (d.rate > 0).then_some(d).context("unknown sample rate")
    }

    /// Appends the next block. Returns false at the end of the stream.
    pub fn next(&mut self, out: &mut Vec<Frame>) -> Result<bool> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(false),
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(e) => return Err(anyhow!("{e}")),
            };
            if packet.track_id != self.track {
                continue;
            }
            let buf = match self.decoder.decode(&packet) {
                Ok(b) => b,
                // Damaged packets are skipped, not fatal.
                Err(SymError::DecodeError(_) | SymError::IoError(_)) => continue,
                Err(e) => return Err(anyhow!("{e}")),
            };
            self.rate = buf.spec().rate();
            let channels = buf.spec().channels().count().max(1);
            self.scratch.resize(buf.samples_interleaved(), 0.0);
            buf.copy_to_slice_interleaved(&mut self.scratch);
            let frames = self.scratch.len() / channels;
            let skip = self.skip.min(frames);
            self.skip -= skip;
            out.extend(self.scratch.chunks_exact(channels).skip(skip).map(downmix));
            if frames > skip {
                return Ok(true);
            }
        }
    }

    pub fn seek(&mut self, secs: f64) -> Result<()> {
        let time = Time::try_from_secs_f64(secs.max(0.0)).context("bad seek position")?;
        let to = self
            .format
            .seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) })
            .map_err(|e| anyhow!("cannot seek ({e})"))?;
        self.decoder.reset();
        // The demuxer lands on a packet boundary; drop the samples before the target.
        self.skip = self.base.map_or(0, |b| {
            let at = b.calc_time_saturating(to.actual_ts).as_secs_f64();
            ((secs - at).clamp(0.0, 5.0) * self.rate as f64).round() as usize
        });
        Ok(())
    }
}

fn downmix(s: &[f32]) -> Frame {
    match s {
        [m] => [*m, *m],
        [l, r] => [*l, *r],
        // FL FR FC, then LFE (dropped) and surround pairs.
        [l, r, c, rest @ ..] => {
            let surround = rest.get(1..).unwrap_or(&[]);
            let side = |i: usize| surround.iter().skip(i).step_by(2).sum::<f32>();
            let norm = 1.0 / (1.0 + 0.707 * (1.0 + (surround.len() / 2) as f32));
            [(l + 0.707 * (c + side(0))) * norm, (r + 0.707 * (c + side(1))) * norm]
        }
        [] => [0.0; 2],
    }
}

struct Segment {
    source: Source,
    start: u64,
    offset: f64,
}

struct Worker {
    commands: Receiver<Command>,
    events: Sender<Event>,
    shared: Arc<Shared>,
    device: Option<String>,
    output: Option<Output>,
    ring: Option<HeapProd<Frame>>,
    rate: u32,
    current: Option<(Source, Decoder)>,
    resampler: Option<Resampler>,
    pending: VecDeque<Frame>,
    block: Vec<Frame>,
    pushed: u64,
    segments: VecDeque<Segment>,
    audible: Option<Source>,
    waiting: bool,
    active: bool,
}

impl Worker {
    fn new(
        commands: Receiver<Command>,
        events: Sender<Event>,
        shared: Arc<Shared>,
        device: Option<String>,
    ) -> Self {
        Worker {
            commands,
            events,
            shared,
            device,
            output: None,
            ring: None,
            rate: 48000,
            current: None,
            resampler: None,
            pending: VecDeque::new(),
            block: Vec::new(),
            pushed: 0,
            segments: VecDeque::new(),
            audible: None,
            waiting: false,
            active: false,
        }
    }

    fn emit(&self, e: Event) {
        self.events.send(e).ok();
    }

    fn run(mut self) {
        self.open_output();
        loop {
            let idle = !self.active || self.ring.as_ref().is_some_and(|r| r.vacant_len() < 2048);
            let wait = Duration::from_millis(if !self.active { 100 } else if idle || self.waiting { 5 } else { 0 });
            match self.commands.recv_timeout(wait) {
                Ok(c) => self.command(c),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Err(_) => {}
            }
            if self.shared.broken.swap(false, Relaxed) {
                self.device = None;
                self.reopen();
            }
            if self.active {
                self.fill();
                self.track_position();
            }
        }
    }

    fn open_output(&mut self) {
        self.output = None;
        let null = std::env::var("UNDERTONE_OUTPUT").is_ok_and(|v| v == "null");
        let opened = if null || cfg!(test) {
            Err(anyhow!("silent output selected"))
        } else {
            open_device(self.device.as_deref(), &self.shared).or_else(|e| match self.device {
                Some(_) => open_device(None, &self.shared),
                None => Err(e),
            })
        };
        let (output, ring, rate, label) = opened.unwrap_or_else(|e| {
            let (o, r, rate) = open_null(&self.shared);
            (o, r, rate, format!("No sound: {e}"))
        });
        self.output = Some(output);
        self.ring = Some(ring);
        self.rate = rate;
        self.resampler = None;
        self.shared.rate.store(rate, Relaxed);
        self.shared.eq_version.fetch_add(1, Release);
        self.emit(Event::Output(label));
    }

    fn reopen(&mut self) {
        let at = f64::from_bits(self.shared.position.load(Relaxed));
        let resume = self.audible.clone().filter(|_| self.active);
        self.open_output();
        if let Some(s) = resume {
            self.play(s, at);
        }
    }

    fn command(&mut self, c: Command) {
        match c {
            Command::Play(source, at) => {
                self.shared.paused.store(false, Relaxed);
                self.play(source, at);
            }
            Command::Next(next) => {
                if !std::mem::take(&mut self.waiting) {
                    return;
                }
                let Some(source) = next else {
                    self.drain_resampler();
                    return;
                };
                match Decoder::open(&source.path) {
                    Ok(d) => {
                        if self.resampler.as_ref().is_some_and(|r| r.from != d.rate) {
                            self.drain_resampler();
                        }
                        self.begin(source, d, 0.0);
                    }
                    Err(e) => {
                        self.waiting = true;
                        self.emit(Event::Failed(source.id, e.to_string()));
                    }
                }
            }
            Command::Pause(p) => self.shared.paused.store(p, Relaxed),
            Command::Stop => {
                self.reset();
                self.active = false;
                self.audible = None;
                self.shared.paused.store(false, Relaxed);
            }
            Command::Device(d) => {
                self.device = d;
                self.reopen();
            }
        }
    }

    /// Empties everything that is queued, including the ring on the callback's side.
    fn reset(&mut self) {
        self.current = None;
        self.resampler = None;
        self.waiting = false;
        self.pending.clear();
        self.segments.clear();
        self.pushed = 0;
        self.shared.flush.store(true, Release);
        let deadline = Instant::now() + Duration::from_millis(300);
        while self.shared.flush.load(Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.shared.position.store(0f64.to_bits(), Relaxed);
    }

    fn play(&mut self, source: Source, at: f64) {
        self.reset();
        let opened = Decoder::open(&source.path).and_then(|mut d| {
            if at > 0.0 {
                d.seek(at)?;
            }
            Ok(d)
        });
        match opened {
            Ok(d) => {
                self.active = true;
                self.audible = None;
                self.shared.position.store(at.to_bits(), Relaxed);
                self.begin(source, d, at);
            }
            Err(e) => {
                self.active = false;
                self.audible = None;
                self.emit(Event::Failed(source.id, e.to_string()));
            }
        }
    }

    fn begin(&mut self, source: Source, d: Decoder, offset: f64) {
        let start = self.pushed + self.pending.len() as u64;
        self.segments.push_back(Segment { source: source.clone(), start, offset });
        self.current = Some((source, d));
    }

    fn drain_resampler(&mut self) {
        if let Some(mut r) = self.resampler.take() {
            let mut tail = Vec::new();
            r.flush(&mut tail);
            self.pending.extend(tail);
        }
    }

    fn fill(&mut self) {
        while self.pending.len() < 4096 {
            let Some((source, decoder)) = &mut self.current else { break };
            self.block.clear();
            let more = match decoder.next(&mut self.block) {
                Ok(more) => more,
                Err(e) => {
                    let e = Event::Damaged(source.id, e.to_string());
                    self.events.send(e).ok();
                    false
                }
            };
            if more {
                let gain = source.gain;
                self.block.iter_mut().for_each(|f| *f = [f[0] * gain, f[1] * gain]);
                let (from, to) = (decoder.rate, self.rate);
                if self.resampler.as_ref().is_none_or(|r| r.from != from) {
                    self.resampler = Some(Resampler::new(from, to));
                }
                let mut out = Vec::new();
                self.resampler.as_mut().unwrap().process(&self.block, &mut out);
                self.pending.extend(out);
            } else {
                let id = source.id;
                self.current = None;
                self.waiting = true;
                self.emit(Event::NeedNext(id));
            }
        }
        if let Some(ring) = &mut self.ring {
            let n = ring.push_slice(self.pending.make_contiguous());
            self.pending.drain(..n);
            self.pushed += n as u64;
        }
    }

    fn track_position(&mut self) {
        let played = self.shared.played.load(Acquire);
        while self.segments.get(1).is_some_and(|s| s.start <= played) {
            self.segments.pop_front();
        }
        let Some(seg) = self.segments.front() else { return };
        let position = seg.offset + played.saturating_sub(seg.start) as f64 / self.rate as f64;
        self.shared.position.store(position.to_bits(), Relaxed);
        if self.audible.as_ref().is_none_or(|a| a.id != seg.source.id) {
            let source = seg.source.clone();
            let id = source.id;
            self.audible = Some(source);
            self.emit(Event::Started(id));
        }
        let drained = self.current.is_none() && !self.waiting && self.pending.is_empty();
        if drained && played >= self.pushed {
            self.reset();
            self.active = false;
            self.audible = None;
            self.emit(Event::Finished);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(name: &str, rate: u32, samples: &[f32]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("undertone-{}-{name}.wav", std::process::id()));
        let n = samples.len() as u32 * 2;
        let mut b = Vec::new();
        b.extend(b"RIFF");
        b.extend((36 + n).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * 2).to_le_bytes());
        b.extend(2u16.to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(n.to_le_bytes());
        for s in samples {
            b.extend(((s * 32767.0) as i16).to_le_bytes());
        }
        std::fs::write(&path, b).unwrap();
        path
    }

    fn sine(rate: u32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| 0.5 * (std::f64::consts::TAU * 441.0 * i as f64 / rate as f64).sin() as f32)
            .collect()
    }

    fn wait(e: &Engine, want: Event) {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if e.events.recv_timeout(Duration::from_millis(100)).is_ok_and(|x| x == want) {
                return;
            }
        }
        panic!("timed out waiting for {want:?}");
    }

    /// One sine split over two files must come out as one unbroken sine.
    #[test]
    fn transitions_are_gapless_with_resampling() {
        let whole = sine(44100, 44100);
        let a = wav("a", 44100, &whole[..20011]);
        let b = wav("b", 44100, &whole[20011..]);
        let e = Engine::start(None);
        e.send(Command::Play(Source { id: 1, path: a.clone(), gain: 1.0 }, 0.0));
        wait(&e, Event::NeedNext(1));
        e.send(Command::Next(Some(Source { id: 2, path: b.clone(), gain: 1.0 })));
        // The second file fits in the ring, so it is decoded before it is heard.
        wait(&e, Event::NeedNext(2));
        e.send(Command::Next(None));
        wait(&e, Event::Started(2));
        wait(&e, Event::Finished);
        let got = e.shared.capture.lock().clone();
        assert!((got.len() as i64 - 48000).abs() <= 2, "{} frames", got.len());
        let ideal = sine(48000, 48000);
        let worst = (200..47800).map(|i| (got[i][0] - ideal[i]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.001, "largest deviation {worst}");
        for p in [a, b] {
            std::fs::remove_file(p).ok();
        }
    }

    #[test]
    fn seeks_to_the_exact_sample() {
        let ramp: Vec<f32> = (0..44100).map(|i| i as f32 / 44100.0).collect();
        let p = wav("ramp", 44100, &ramp);
        let mut d = Decoder::open(&p).unwrap();
        d.seek(0.5).unwrap();
        let mut out = Vec::new();
        d.next(&mut out).unwrap();
        assert!((out[0][0] - 0.5).abs() < 0.0002, "{}", out[0][0]);
        std::fs::remove_file(p).ok();
    }

    #[test]
    fn reports_unplayable_files() {
        let e = Engine::start(None);
        e.send(Command::Play(Source { id: 7, path: "/nonexistent.mp3".into(), gain: 1.0 }, 0.0));
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if let Ok(Event::Failed(7, _)) = e.events.recv_timeout(Duration::from_millis(100)) {
                return;
            }
        }
        panic!("no failure reported");
    }
}
