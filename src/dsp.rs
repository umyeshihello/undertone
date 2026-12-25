//! Signal processing: sample-rate conversion, the equaliser and the spectrum.

use rustfft::{FftPlanner, num_complex::Complex32};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

/// Streaming stereo windowed-sinc converter. State survives between tracks, which keeps
/// gapless transitions seamless.
pub struct Resampler {
    up: usize,
    down: usize,
    taps: usize,
    table: Vec<f32>,
    buf: Vec<[f32; 2]>,
    phase: usize,
    pub from: u32,
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        term *= (x / (2.0 * k as f64)).powi(2);
        sum += term;
    }
    sum
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let g = gcd(from, to).max(1);
        let (up, down) = ((to / g) as usize, (from / g) as usize);
        // Going down in rate, the low-pass must move below the new Nyquist and so get longer.
        let ratio = (to as f64 / from as f64).min(1.0);
        let taps = ((64.0 / ratio).ceil() as usize).next_multiple_of(2);
        let cutoff = 0.94 * ratio;
        let beta = 9.0;
        let half = taps as f64 / 2.0;
        let mut table = Vec::with_capacity(up * taps);
        for p in 0..up {
            let frac = p as f64 / up as f64;
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    let x = i as f64 - (half - 1.0) - frac;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { (PI * x * cutoff).sin() / (PI * x * cutoff) };
                    let w = (1.0 - (x / half).powi(2)).max(0.0).sqrt();
                    sinc * bessel_i0(beta * w) / bessel_i0(beta)
                })
                .collect();
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|v| (v / sum) as f32));
        }
        // Half a filter of leading silence cancels the filter delay.
        Resampler { up, down, taps, table, buf: vec![[0.0; 2]; taps / 2 - 1], phase: 0, from }
    }

    pub fn process(&mut self, input: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        if self.up == self.down {
            out.extend_from_slice(input);
            return;
        }
        self.buf.extend_from_slice(input);
        let mut at = 0;
        while at + self.taps <= self.buf.len() {
            let row = &self.table[self.phase * self.taps..][..self.taps];
            let (mut l, mut r) = (0.0, 0.0);
            for (h, s) in row.iter().zip(&self.buf[at..at + self.taps]) {
                l += h * s[0];
                r += h * s[1];
            }
            out.push([l, r]);
            self.phase += self.down;
            at += self.phase / self.up;
            self.phase %= self.up;
        }
        self.buf.drain(..at.min(self.buf.len()));
    }

    /// Emits what is still inside the filter.
    pub fn flush(&mut self, out: &mut Vec<[f32; 2]>) {
        if self.up != self.down {
            self.process(&vec![[0.0; 2]; self.taps / 2], out);
        }
    }
}

pub const EQ_BANDS: [f32; 10] =
    [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

#[derive(Clone, Copy, Default)]
struct Biquad {
    c: [f32; 5],
    z: [[f32; 2]; 2],
}

/// Ten peaking filters, one octave apart.
#[derive(Default)]
pub struct Equalizer {
    bands: [Biquad; 10],
    active: [bool; 10],
}

impl Equalizer {
    pub fn set(&mut self, gains_db: &[f32; 10], rate: f32) {
        for (i, (&f, &db)) in EQ_BANDS.iter().zip(gains_db).enumerate() {
            self.active[i] = db.abs() > 0.05 && f < rate * 0.45;
            if !self.active[i] {
                self.bands[i].z = Default::default();
                continue;
            }
            let a = 10f32.powf(db / 40.0);
            let w = std::f32::consts::TAU * f / rate;
            let alpha = w.sin() / (2.0 * std::f32::consts::SQRT_2);
            let a0 = 1.0 + alpha / a;
            self.bands[i].c = [
                (1.0 + alpha * a) / a0,
                -2.0 * w.cos() / a0,
                (1.0 - alpha * a) / a0,
                -2.0 * w.cos() / a0,
                (1.0 - alpha / a) / a0,
            ];
        }
    }

    pub fn run(&mut self, frame: &mut [f32; 2]) {
        for (b, _) in self.bands.iter_mut().zip(self.active).filter(|(_, a)| *a) {
            for (x, z) in frame.iter_mut().zip(&mut b.z) {
                let y = b.c[0] * *x + z[0];
                z[0] = b.c[1] * *x - b.c[3] * y + z[1];
                z[1] = b.c[2] * *x - b.c[4] * y;
                *x = y;
            }
        }
    }
}

pub const FFT: usize = 4096;

/// Lock-free history of the most recent output, written by the audio callback.
pub struct Tap {
    data: Vec<AtomicU32>,
    head: AtomicUsize,
}

impl Default for Tap {
    fn default() -> Self {
        Tap { data: (0..FFT).map(|_| AtomicU32::new(0)).collect(), head: AtomicUsize::new(0) }
    }
}

impl Tap {
    pub fn push(&self, v: f32) {
        let h = self.head.load(Relaxed);
        self.data[h % FFT].store(v.to_bits(), Relaxed);
        self.head.store(h.wrapping_add(1), Relaxed);
    }

    /// Bar heights from 0 to 1, log-spaced from 30 Hz to 18 kHz over an 80 dB range.
    pub fn spectrum(&self, bars: usize, rate: f32, planner: &mut FftPlanner<f32>) -> Vec<f32> {
        let head = self.head.load(Relaxed);
        let mut buf: Vec<Complex32> = (0..FFT)
            .map(|i| {
                let v = f32::from_bits(self.data[(head + i) % FFT].load(Relaxed));
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT as f32).cos();
                Complex32::new(v * w, 0.0)
            })
            .collect();
        planner.plan_fft_forward(FFT).process(&mut buf);
        let bin = |f: f32| f * FFT as f32 / rate;
        let edge = |i: usize| bin(30.0 * 600f32.powf(i as f32 / bars as f32));
        (0..bars)
            .map(|i| {
                let lo = (edge(i) as usize).clamp(1, FFT / 2 - 1);
                let hi = (edge(i + 1) as usize).clamp(lo + 1, FFT / 2);
                let peak = buf[lo..hi].iter().map(|c| c.norm()).fold(0.0, f32::max);
                let db = 20.0 * (peak * 4.0 / FFT as f32).max(1e-9).log10();
                ((db + 80.0) / 80.0).clamp(0.0, 1.0)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f64, rate: f64, n: usize) -> Vec<[f32; 2]> {
        (0..n).map(|i| [(2.0 * PI * f * i as f64 / rate).sin() as f32; 2]).collect()
    }

    /// Error of a converted sine against the ideal one, in dB.
    fn error_db(from: u32, to: u32) -> f64 {
        let mut r = Resampler::new(from, to);
        let mut out = Vec::new();
        for chunk in sine(1000.0, from as f64, from as usize).chunks(777) {
            r.process(chunk, &mut out);
        }
        r.flush(&mut out);
        assert!((out.len() as i64 - to as i64).abs() <= 2, "{} frames for {to}", out.len());
        let ideal = sine(1000.0, to as f64, to as usize);
        let range = 2000..to as usize - 2000;
        let e: f64 = range.clone().map(|i| ((out[i][0] - ideal[i][0]) as f64).powi(2)).sum();
        10.0 * (e / range.len() as f64 / 0.5).log10()
    }

    #[test]
    fn resampler_is_accurate_and_aligned() {
        for (a, b) in [(44100, 48000), (48000, 44100), (96000, 44100), (22050, 48000)] {
            let e = error_db(a, b);
            assert!(e < -80.0, "{a}->{b}: {e:.1} dB");
        }
    }

    #[test]
    fn downsampling_rejects_aliases() {
        let mut r = Resampler::new(96000, 44100);
        let mut out = Vec::new();
        r.process(&sine(30000.0, 96000.0, 96000), &mut out);
        let peak = out[2000..40000].iter().map(|s| s[0].abs()).fold(0.0, f32::max);
        assert!(peak < 0.001, "{peak}");
    }

    #[test]
    fn equalizer_boosts_its_band_only() {
        let gain = |f: f64| {
            let mut eq = Equalizer::default();
            let mut g = [0.0; 10];
            g[5] = 6.0;
            eq.set(&g, 48000.0);
            let mut s = sine(f, 48000.0, 48000);
            s.iter_mut().for_each(|x| eq.run(x));
            s[24000..].iter().map(|x| x[0].abs()).fold(0.0, f32::max)
        };
        assert!((gain(1000.0) - 1.995).abs() < 0.02);
        assert!((gain(60.0) - 1.0).abs() < 0.02);
    }
}
