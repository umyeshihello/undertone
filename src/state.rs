//! What survives a restart. Settings and playlists live in `state.json`, the scanned
//! library in `library.json`.

use crate::playlist::{Order, Playlist};
use crate::track::{GainMode, Track};
use anyhow::Result;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub title: String,
    pub pattern: String,
    /// Zero means "take the remaining space".
    pub width: f32,
    pub right: bool,
}

/// Which panels are shown and where. Presets are starting points; every part can be toggled.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// A tall deck with title and spectrum at the bottom, instead of the one-row toolbar.
    pub deck: bool,
    pub tree: bool,
    pub art: bool,
    pub details: bool,
    /// Cover and details go in a column of their own on the right.
    pub right: bool,
    pub tabs: bool,
    pub status: bool,
}

impl Default for Layout {
    fn default() -> Self {
        LAYOUTS[0].1
    }
}

const TOOLBAR: Layout =
    Layout { deck: false, tree: true, art: true, details: false, right: false, tabs: true, status: true };

pub const LAYOUTS: [(&str, Layout); 5] = [
    ("Library and cover", TOOLBAR),
    ("Library and details", Layout { details: true, art: false, ..TOOLBAR }),
    ("Three columns", Layout { details: true, right: true, ..TOOLBAR }),
    ("Playlist only", Layout { tree: false, art: false, ..TOOLBAR }),
    ("Deck", Layout { deck: true, ..TOOLBAR }),
];

/// Columns offered in the header's menu: title, pattern, width, right-aligned.
pub const COLUMNS: [(&str, &str, f32, bool); 11] = [
    ("No.", "[%discnumber%-][%tracknumber%]", 52.0, true),
    ("Title", "%title%", 0.0, false),
    ("Artist", "[%artist%]", 190.0, false),
    ("Album", "[%album%]", 180.0, false),
    ("Year", "[%year%]", 52.0, true),
    ("Genre", "[%genre%]", 110.0, false),
    ("Format", "%codec%[ %bitrate%k]", 104.0, false),
    ("Sample rate", "[%samplerate% Hz]", 90.0, true),
    ("File name", "%filename_ext%", 200.0, false),
    ("Folder", "%directoryname%", 160.0, false),
    ("Length", "[%length%]", 64.0, true),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Only read, from settings written before there were several palettes.
    #[serde(skip_serializing)]
    light: bool,
    pub palette: usize,
    pub roomy: bool,
    pub layout: Layout,
    pub sidebar_right: f32,
    pub volume_db: f32,
    pub order: Order,
    pub cursor_follows_playback: bool,
    pub playback_follows_cursor: bool,
    pub gain_mode: GainMode,
    pub preamp_db: f32,
    pub eq_on: bool,
    pub eq: [f32; 10],
    pub device: Option<String>,
    pub sidebar: f32,
    pub view: usize,
    pub group: String,
    pub now_playing: String,
    pub columns: Vec<Column>,
    pub window: Option<[f32; 4]>,
}

impl Column {
    pub fn preset(name: &str) -> Option<Column> {
        COLUMNS.iter().find(|c| c.0 == name).map(|(title, pattern, width, right)| Column {
            title: (*title).into(),
            pattern: (*pattern).into(),
            width: *width,
            right: *right,
        })
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            light: false,
            palette: 0,
            roomy: false,
            layout: Layout::default(),
            sidebar_right: 240.0,
            volume_db: 0.0,
            order: Order::Default,
            cursor_follows_playback: false,
            playback_follows_cursor: false,
            gain_mode: GainMode::Album,
            preamp_db: 0.0,
            eq_on: false,
            eq: [0.0; 10],
            device: None,
            sidebar: 270.0,
            view: 0,
            group: "$if2(%album artist%,Unknown artist)[ · %album%][ · %year%]".into(),
            now_playing: "%title%[ — %artist%][ · %album%]".into(),
            columns: ["No.", "Title", "Artist", "Format", "Length"].iter().filter_map(|n| Column::preset(n)).collect(),
            window: None,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedList {
    name: String,
    cursor: usize,
    paths: Vec<PathBuf>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedState {
    settings: Settings,
    active: usize,
    playlists: Vec<SavedList>,
    /// Playlist entries that are not in the library.
    loose: Vec<Arc<Track>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub folders: Vec<PathBuf>,
    pub tracks: Vec<Arc<Track>>,
}

pub struct Loaded {
    pub settings: Settings,
    pub active: usize,
    pub playlists: Vec<Playlist>,
    pub library: Library,
}

pub fn dir() -> PathBuf {
    let var = |n: &str| std::env::var_os(n).map(PathBuf::from).filter(|p| p.is_absolute());
    if let Some(d) = var("UNDERTONE_DIR") {
        return d;
    }
    let home = || var("HOME").unwrap_or_else(|| ".".into());
    let base = if cfg!(target_os = "macos") {
        home().join("Library/Application Support")
    } else if cfg!(windows) {
        var("APPDATA").unwrap_or_else(home)
    } else {
        var("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config"))
    };
    base.join("undertone")
}

/// A damaged file is set aside rather than overwritten.
fn read<T: Default + DeserializeOwned>(path: &Path) -> T {
    let Ok(bytes) = std::fs::read(path) else { return T::default() };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        eprintln!("{}: {e}; keeping it as .bad and starting fresh", path.display());
        std::fs::rename(path, path.with_extension("json.bad")).ok();
        T::default()
    })
}

/// Written to a temporary file first, so a crash cannot leave half a file behind.
fn write(path: &Path, bytes: Vec<u8>) -> Result<()> {
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

pub fn load(dir: &Path) -> Loaded {
    let mut saved: SavedState = read(&dir.join("state.json"));
    if std::mem::take(&mut saved.settings.light) {
        saved.settings.palette = 1;
    }
    let library: Library = read(&dir.join("library.json"));
    let known: HashMap<&PathBuf, &Arc<Track>> =
        library.tracks.iter().chain(&saved.loose).map(|t| (&t.path, t)).collect();
    let mut playlists: Vec<Playlist> = saved
        .playlists
        .iter()
        .map(|s| {
            let mut p = Playlist::new(s.name.clone());
            p.insert(0, s.paths.iter().map(|path| match known.get(path) {
                Some(t) => (*t).clone(),
                None => Arc::new(Track::read(path)),
            }));
            p.selected.clear();
            p.cursor = s.cursor.min(p.items.len().saturating_sub(1));
            p
        })
        .collect();
    if playlists.is_empty() {
        playlists.push(Playlist::new("Playlist 1"));
    }
    Loaded {
        active: saved.active.min(playlists.len() - 1),
        settings: saved.settings,
        playlists,
        library,
    }
}

pub fn save_state(dir: &Path, settings: &Settings, active: usize, lists: &[Playlist], library: &[Arc<Track>]) -> Result<()> {
    let mut have: HashSet<&PathBuf> = library.iter().map(|t| &t.path).collect();
    let mut loose = Vec::new();
    for i in lists.iter().flat_map(|l| &l.items) {
        if have.insert(&i.track.path) {
            loose.push(i.track.clone());
        }
    }
    let state = SavedState {
        settings: settings.clone(),
        active,
        playlists: lists
            .iter()
            .map(|l| SavedList {
                name: l.name.clone(),
                cursor: l.cursor,
                paths: l.items.iter().map(|i| i.track.path.clone()).collect(),
            })
            .collect(),
        loose,
    };
    write(&dir.join("state.json"), serde_json::to_vec_pretty(&state)?)
}

pub fn save_library(dir: &Path, library: &Library) -> Result<()> {
    write(&dir.join("library.json"), serde_json::to_vec(library)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_and_survives_damage() {
        let dir = std::env::temp_dir().join(format!("undertone-state-{}", std::process::id()));
        let t = |p: &str| Arc::new(Track { path: p.into(), codec: "X".into(), ..Default::default() });
        let library = Library { folders: vec!["/m".into()], tracks: vec![t("/m/a.mp3")] };
        let mut list = Playlist::new("Mix");
        list.insert(0, [t("/m/a.mp3"), t("/other/b.mp3")]);
        let settings = Settings { volume_db: -7.5, palette: 2, ..Default::default() };
        save_library(&dir, &library).unwrap();
        save_state(&dir, &settings, 0, &[list], &library.tracks).unwrap();

        let l = load(&dir);
        assert_eq!(l.settings, settings);
        assert_eq!(l.playlists[0].name, "Mix");
        assert_eq!(l.playlists[0].items[1].track.codec, "X");
        assert!(Arc::ptr_eq(&l.playlists[0].items[0].track, &l.library.tracks[0]));

        // Settings from before palettes and layouts existed still load.
        std::fs::write(dir.join("state.json"), r#"{"settings":{"light":true,"volume_db":-3.0}}"#).unwrap();
        let old = load(&dir).settings;
        assert_eq!((old.palette, old.volume_db, old.layout), (1, -3.0, Layout::default()));

        std::fs::write(dir.join("state.json"), "{oops").unwrap();
        assert_eq!(load(&dir).playlists.len(), 1);
        assert!(dir.join("state.json.bad").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
