//! Track metadata: reading, writing and artwork, on top of `lofty`.

use anyhow::{Context as _, Result};
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::PictureType;
use lofty::tag::{ItemKey, Tag, TagExt};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const EXTENSIONS: &[&str] = &[
    "mp3", "mp2", "mp1", "flac", "ogg", "oga", "m4a", "m4b", "mp4", "aac", "wav", "wave", "aif",
    "aiff", "aifc", "caf", "mka",
];

/// Tag fields we understand, with the names used by title formatting and queries.
pub const FIELDS: &[(&str, ItemKey)] = &[
    ("TITLE", ItemKey::TrackTitle),
    ("ARTIST", ItemKey::TrackArtist),
    ("ALBUM", ItemKey::AlbumTitle),
    ("ALBUM ARTIST", ItemKey::AlbumArtist),
    ("DATE", ItemKey::RecordingDate),
    ("GENRE", ItemKey::Genre),
    ("TRACKNUMBER", ItemKey::TrackNumber),
    ("TOTALTRACKS", ItemKey::TrackTotal),
    ("DISCNUMBER", ItemKey::DiscNumber),
    ("TOTALDISCS", ItemKey::DiscTotal),
    ("COMPOSER", ItemKey::Composer),
    ("PERFORMER", ItemKey::Performer),
    ("CONDUCTOR", ItemKey::Conductor),
    ("PUBLISHER", ItemKey::Publisher),
    ("COMMENT", ItemKey::Comment),
    ("REPLAYGAIN_TRACK_GAIN", ItemKey::ReplayGainTrackGain),
    ("REPLAYGAIN_TRACK_PEAK", ItemKey::ReplayGainTrackPeak),
    ("REPLAYGAIN_ALBUM_GAIN", ItemKey::ReplayGainAlbumGain),
    ("REPLAYGAIN_ALBUM_PEAK", ItemKey::ReplayGainAlbumPeak),
];

/// Fields offered in the Properties dialog.
pub const EDITABLE: &[&str] = &[
    "TITLE", "ARTIST", "ALBUM", "ALBUM ARTIST", "DATE", "GENRE", "TRACKNUMBER", "TOTALTRACKS",
    "DISCNUMBER", "TOTALDISCS", "COMPOSER", "COMMENT",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub path: PathBuf,
    pub tags: BTreeMap<String, Vec<String>>,
    pub duration: f64,
    pub codec: String,
    pub bitrate: u32,
    pub sample_rate: u32,
    pub channels: u32,
    pub bits: u32,
    pub size: u64,
    pub mtime: u64,
}

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn stat(path: &Path) -> (u64, u64) {
    std::fs::metadata(path)
        .map(|m| {
            let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            (m.len(), t.map_or(0, |d| d.as_secs()))
        })
        .unwrap_or_default()
}

impl Track {
    /// Reads a file. Unreadable tags still produce a usable entry, so the file can be tried.
    pub fn read(path: &Path) -> Track {
        let (size, mtime) = stat(path);
        let mut track = Track {
            path: path.to_owned(),
            size,
            mtime,
            codec: path
                .extension()
                .map(|e| e.to_string_lossy().to_uppercase())
                .unwrap_or_default(),
            ..Default::default()
        };
        let Ok(file) = lofty::read_from_path(path) else {
            return track;
        };
        let p = file.properties();
        track.duration = p.duration().as_secs_f64();
        track.bitrate = p.audio_bitrate().or(p.overall_bitrate()).unwrap_or(0);
        track.sample_rate = p.sample_rate().unwrap_or(0);
        track.channels = p.channels().unwrap_or(0) as u32;
        track.bits = p.bit_depth().unwrap_or(0) as u32;
        track.codec = match file.file_type() {
            lofty::file::FileType::Mpeg => "MP3".into(),
            lofty::file::FileType::Flac => "FLAC".into(),
            lofty::file::FileType::Vorbis => "Vorbis".into(),
            lofty::file::FileType::Mp4 if track.bits > 0 => "ALAC".into(),
            lofty::file::FileType::Mp4 | lofty::file::FileType::Aac => "AAC".into(),
            lofty::file::FileType::Wav | lofty::file::FileType::Aiff => "PCM".into(),
            _ => track.codec,
        };
        // The primary tag wins; others only fill gaps.
        for tag in file.primary_tag().into_iter().chain(file.tags()) {
            for (name, key) in FIELDS {
                let values: Vec<String> = tag
                    .get_strings(*key)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !values.is_empty() {
                    track.tags.entry((*name).into()).or_insert(values);
                }
            }
            if let Some(year) = tag.get_string(ItemKey::Year) {
                track.tags.entry("DATE".into()).or_insert_with(|| vec![year.into()]);
            }
        }
        track
    }

    pub fn tag(&self, name: &str) -> Option<String> {
        self.tags.get(name).map(|v| v.join(", "))
    }

    /// Field lookup shared by title formatting and queries. `name` must be uppercase.
    pub fn field(&self, name: &str) -> Option<String> {
        let nonzero = |v: u32| (v > 0).then(|| v.to_string());
        let number = |tag: &str| {
            let raw = self.tag(tag)?;
            let head = raw.split('/').next().unwrap_or("").trim().to_owned();
            Some(head).filter(|s| !s.is_empty())
        };
        match name {
            "ARTIST" => self.tag("ARTIST").or_else(|| self.tag("ALBUM ARTIST")),
            "ALBUM ARTIST" => self.tag("ALBUM ARTIST").or_else(|| self.tag("ARTIST")),
            "TRACK ARTIST" => {
                let artist = self.tag("ARTIST")?;
                (Some(&artist) != self.tag("ALBUM ARTIST").as_ref()
                    && self.tags.contains_key("ALBUM ARTIST"))
                .then_some(artist)
            }
            "TITLE" => self.tag("TITLE").or_else(|| self.field("FILENAME")),
            "TRACKNUMBER" | "TRACK" => number("TRACKNUMBER").map(|n| format!("{n:0>2}")),
            "TRACK NUMBER" => {
                number("TRACKNUMBER").map(|n| n.trim_start_matches('0').to_owned())
            }
            "DISCNUMBER" | "DISC" => number("DISCNUMBER"),
            "YEAR" => self.tag("DATE").map(|d| d.chars().take(4).collect()),
            "FILENAME" => self.path.file_stem().map(|s| s.to_string_lossy().into()),
            "FILENAME_EXT" => self.path.file_name().map(|s| s.to_string_lossy().into()),
            "DIRECTORYNAME" => self
                .path
                .parent()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().into()),
            "PATH" => Some(self.path.to_string_lossy().into()),
            "LENGTH" => (self.duration > 0.0).then(|| fmt_time(self.duration)),
            "LENGTH_SECONDS" => {
                (self.duration > 0.0).then(|| (self.duration.round() as u64).to_string())
            }
            "CODEC" => Some(self.codec.clone()),
            "BITRATE" => nonzero(self.bitrate),
            "SAMPLERATE" => nonzero(self.sample_rate),
            "BITSPERSAMPLE" => nonzero(self.bits),
            "CHANNELS" => match self.channels {
                0 => None,
                1 => Some("mono".into()),
                2 => Some("stereo".into()),
                n => Some(format!("{n}ch")),
            },
            "FILESIZE" => Some(self.size.to_string()),
            _ => self.tag(name),
        }
    }

    fn replaygain_value(&self, name: &str) -> Option<f32> {
        let raw = self.tag(name)?;
        raw.trim().trim_end_matches(|c: char| c.is_alphabetic() || c == ' ').parse().ok()
    }

    /// Linear gain for a ReplayGain mode, limited so the known peak does not clip.
    pub fn replaygain(&self, mode: GainMode, preamp_db: f32) -> f32 {
        let track = ("REPLAYGAIN_TRACK_GAIN", "REPLAYGAIN_TRACK_PEAK");
        let album = ("REPLAYGAIN_ALBUM_GAIN", "REPLAYGAIN_ALBUM_PEAK");
        let order = match mode {
            GainMode::Off => return 1.0,
            GainMode::Track => [track, album],
            GainMode::Album => [album, track],
        };
        for (gain, peak) in order {
            if let Some(db) = self.replaygain_value(gain) {
                let linear = 10f32.powf((db + preamp_db) / 20.0);
                let peak = self.replaygain_value(peak).unwrap_or(0.0);
                return if peak > 0.0 { linear.min(1.0 / peak) } else { linear };
            }
        }
        1.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GainMode {
    #[default]
    Off,
    Track,
    Album,
}

/// Writes changed fields. An empty value removes the field.
pub fn write_tags(path: &Path, changes: &[(String, String)]) -> Result<()> {
    let file = lofty::read_from_path(path).context("cannot read tags")?;
    let kind = file.primary_tag_type();
    let mut tag = file.primary_tag().cloned().unwrap_or_else(|| Tag::new(kind));
    for (name, value) in changes {
        let Some((_, key)) = FIELDS.iter().find(|(n, _)| n == name) else {
            continue;
        };
        tag.remove_key(*key);
        if *key == ItemKey::RecordingDate {
            tag.remove_key(ItemKey::Year);
        }
        if !value.is_empty() && !tag.insert_text(*key, value.clone()) {
            anyhow::bail!("{name} is not supported by this file's tag format");
        }
    }
    tag.save_to_path(path, WriteOptions::default()).context("cannot write tags")?;
    Ok(())
}

/// Front cover: embedded picture first, then an image next to the file.
pub fn artwork(path: &Path) -> Option<Vec<u8>> {
    if let Ok(file) = lofty::read_from_path(path) {
        let pictures = || file.tags().iter().flat_map(|t| t.pictures());
        let best = pictures()
            .find(|p| p.pic_type() == PictureType::CoverFront)
            .or_else(|| pictures().next());
        if let Some(p) = best {
            return Some(p.data().to_vec());
        }
    }
    let dir = path.parent()?;
    let mut images: Vec<(usize, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let ext = p.extension()?.to_str()?.to_ascii_lowercase();
            let stem = p.file_stem()?.to_str()?.to_ascii_lowercase();
            let rank = ["cover", "folder", "front", "album"].iter().position(|n| *n == stem)?;
            ["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()).then_some((rank, p))
        })
        .collect();
    images.sort();
    std::fs::read(&images.first()?.1).ok()
}

pub fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (d, h, m, s) = (s / 86400, s / 3600 % 24, s / 60 % 60, s % 60);
    if d > 0 {
        format!("{d}d {h}:{m:02}:{s:02}")
    } else if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn fmt_size(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..=1_048_575 => format!("{:.0} KB", b / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", b / 1_048_576.0),
        _ => format!("{:.2} GB", b / 1_073_741_824.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaygain_respects_mode_and_peak() {
        let mut t = Track::default();
        t.tags.insert("REPLAYGAIN_TRACK_GAIN".into(), vec!["-6.02 dB".into()]);
        t.tags.insert("REPLAYGAIN_ALBUM_GAIN".into(), vec!["+12.00 dB".into()]);
        t.tags.insert("REPLAYGAIN_ALBUM_PEAK".into(), vec!["0.8".into()]);
        assert_eq!(t.replaygain(GainMode::Off, 0.0), 1.0);
        assert!((t.replaygain(GainMode::Track, 0.0) - 0.5).abs() < 0.001);
        assert!((t.replaygain(GainMode::Album, 0.0) - 1.25).abs() < 0.001);
    }

    #[test]
    fn formats_times() {
        assert_eq!(fmt_time(65.9), "1:05");
        assert_eq!(fmt_time(3661.0), "1:01:01");
        assert_eq!(fmt_time(90061.0), "1d 1:01:01");
    }
}
