//! Playlists: contents, selection, playback order, undo and M3U.

use crate::titlefmt::{Env, Format};
use crate::track::Track;
use crate::util::natural_cmp;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn fresh_id() -> u64 {
    NEXT_ID.fetch_add(1, Relaxed)
}

/// `uid` follows an entry through sorting and moving; the same track may appear twice.
#[derive(Clone)]
pub struct Item {
    pub uid: u64,
    pub track: Arc<Track>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Order {
    #[default]
    Default,
    RepeatPlaylist,
    RepeatTrack,
    Random,
    ShuffleTracks,
    ShuffleAlbums,
}

impl Order {
    pub const ALL: [Order; 6] = [
        Order::Default,
        Order::RepeatPlaylist,
        Order::RepeatTrack,
        Order::Random,
        Order::ShuffleTracks,
        Order::ShuffleAlbums,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Order::Default => "In order",
            Order::RepeatPlaylist => "Repeat playlist",
            Order::RepeatTrack => "Repeat track",
            Order::Random => "Random",
            Order::ShuffleTracks => "Shuffle tracks",
            Order::ShuffleAlbums => "Shuffle albums",
        }
    }
}

#[derive(Clone)]
pub struct Playlist {
    pub id: u64,
    pub name: String,
    pub items: Vec<Item>,
    pub selected: BTreeSet<usize>,
    pub cursor: usize,
    anchor: usize,
}

impl Playlist {
    pub fn new(name: impl Into<String>) -> Self {
        Playlist {
            id: fresh_id(),
            name: name.into(),
            items: Vec::new(),
            selected: BTreeSet::new(),
            cursor: 0,
            anchor: 0,
        }
    }

    pub fn index_of(&self, uid: u64) -> Option<usize> {
        self.items.iter().position(|i| i.uid == uid)
    }

    pub fn duration(&self) -> f64 {
        self.items.iter().map(|i| i.track.duration).sum()
    }

    /// Inserts and selects the new entries.
    pub fn insert(&mut self, at: usize, tracks: impl IntoIterator<Item = Arc<Track>>) {
        let at = at.min(self.items.len());
        let new: Vec<Item> =
            tracks.into_iter().map(|track| Item { uid: fresh_id(), track }).collect();
        if new.is_empty() {
            return;
        }
        self.selected = (at..at + new.len()).collect();
        self.cursor = at;
        self.anchor = at;
        self.items.splice(at..at, new);
    }

    pub fn select(&mut self, ix: usize, extend: bool, toggle: bool) {
        if self.items.is_empty() {
            return;
        }
        let ix = ix.min(self.items.len() - 1);
        if extend {
            let (a, b) = (self.anchor.min(ix), self.anchor.max(ix));
            if !toggle {
                self.selected.clear();
            }
            self.selected.extend(a..=b);
        } else if toggle {
            if !self.selected.remove(&ix) {
                self.selected.insert(ix);
            }
            self.anchor = ix;
        } else {
            self.selected = BTreeSet::from([ix]);
            self.anchor = ix;
        }
        self.cursor = ix;
    }

    pub fn select_all(&mut self) {
        self.selected = (0..self.items.len()).collect();
    }

    pub fn selected_tracks(&self) -> Vec<Arc<Track>> {
        self.selected.iter().filter_map(|i| self.items.get(*i)).map(|i| i.track.clone()).collect()
    }

    pub fn remove_selected(&mut self) {
        let first = self.selected.first().copied().unwrap_or(0);
        let gone = std::mem::take(&mut self.selected);
        let mut i = 0;
        self.items.retain(|_| {
            i += 1;
            !gone.contains(&(i - 1))
        });
        if !self.items.is_empty() {
            self.select(first, false, false);
        }
    }

    pub fn crop(&mut self) {
        let keep = std::mem::take(&mut self.selected);
        self.selected = (0..self.items.len()).filter(|i| !keep.contains(i)).collect();
        self.remove_selected();
        self.select_all();
    }

    /// Moves the selection so that it sits before what is now at `to`.
    pub fn move_selected(&mut self, to: usize) {
        let moving = std::mem::take(&mut self.selected);
        let at = to - moving.range(..to).count();
        let (mut kept, mut moved) = (Vec::new(), Vec::new());
        for (i, item) in self.items.drain(..).enumerate() {
            if moving.contains(&i) { moved.push(item) } else { kept.push(item) }
        }
        self.selected = (at..at + moved.len()).collect();
        self.cursor = at;
        self.anchor = at;
        kept.splice(at..at, moved);
        self.items = kept;
    }

    /// Reorders the selection, or everything when fewer than two entries are selected.
    fn rearrange(&mut self, f: impl FnOnce(&mut Vec<Item>)) {
        let slots: Vec<usize> = if self.selected.len() > 1 {
            self.selected.iter().copied().collect()
        } else {
            (0..self.items.len()).collect()
        };
        let mut part: Vec<Item> = slots.iter().map(|i| self.items[*i].clone()).collect();
        f(&mut part);
        for (slot, item) in slots.into_iter().zip(part) {
            self.items[slot] = item;
        }
    }

    pub fn sort(&mut self, pattern: &str, descending: bool) {
        let format = Format::new(pattern);
        self.rearrange(|v| {
            v.sort_by_cached_key(|i| crate::util::Natural(format.eval(&i.track, &Env::default())));
            if descending {
                v.reverse();
            }
        });
    }

    pub fn shuffle(&mut self) {
        use rand::seq::SliceRandom;
        self.rearrange(|v| v.shuffle(&mut rand::rng()));
    }

    pub fn reverse(&mut self) {
        self.rearrange(|v| v.reverse());
    }

    pub fn remove_duplicates(&mut self) {
        let mut seen = HashSet::new();
        self.selected = (0..self.items.len())
            .filter(|i| !seen.insert(self.items[*i].track.path.clone()))
            .collect();
        if !self.selected.is_empty() {
            self.remove_selected();
        }
    }

    /// The entry after (or before) `from`. `auto` is true when a track ended by itself;
    /// pressing Next leaves a repeated track.
    pub fn step(
        &self,
        order: Order,
        from: Option<usize>,
        back: bool,
        auto: bool,
        seed: u64,
    ) -> Option<usize> {
        let n = self.items.len();
        if n == 0 {
            return None;
        }
        let linear = |wrap: bool| match (from, back) {
            (None, _) => Some(0),
            (Some(i), false) if i + 1 < n => Some(i + 1),
            (Some(i), true) if i > 0 => Some(i - 1),
            (Some(_), false) if wrap => Some(0),
            (Some(_), true) if wrap => Some(n - 1),
            _ => None,
        };
        match order {
            Order::Default => linear(false),
            Order::RepeatPlaylist => linear(true),
            Order::RepeatTrack if auto => from.or(Some(0)),
            Order::RepeatTrack => linear(true),
            Order::Random => Some(rand::random_range(0..n)),
            Order::ShuffleTracks | Order::ShuffleAlbums => {
                // Sorting by a seeded hash gives a stable permutation, so Previous retraces
                // Next and newly added tracks slot in without reshuffling the rest.
                let key = |i: usize| {
                    let mut h = DefaultHasher::new();
                    seed.hash(&mut h);
                    if order == Order::ShuffleTracks {
                        self.items[i].uid.hash(&mut h);
                    } else {
                        let t = &self.items[i].track;
                        t.field("ALBUM ARTIST").hash(&mut h);
                        t.field("ALBUM").hash(&mut h);
                    }
                    (h.finish(), i)
                };
                let here = from.map(key);
                let keys = (0..n).map(key);
                let next = match here {
                    None => None,
                    Some(k) if back => keys.clone().filter(|x| *x < k).max(),
                    Some(k) => keys.clone().filter(|x| *x > k).min(),
                };
                let wrapped = if back { keys.max() } else { keys.min() };
                next.or(wrapped).map(|k| k.1)
            }
        }
    }
}

/// Bounded undo history over all playlists. Tracks are shared, so snapshots are cheap.
#[derive(Default)]
pub struct History {
    past: Vec<(Vec<Playlist>, usize)>,
    future: Vec<(Vec<Playlist>, usize)>,
}

impl History {
    pub fn record(&mut self, lists: &[Playlist], active: usize) {
        self.past.push((lists.to_vec(), active));
        self.future.clear();
        if self.past.len() > 50 {
            self.past.remove(0);
        }
    }

    pub fn step(&mut self, lists: &mut Vec<Playlist>, active: &mut usize, redo: bool) -> bool {
        let (from, to) =
            if redo { (&mut self.future, &mut self.past) } else { (&mut self.past, &mut self.future) };
        let Some((l, a)) = from.pop() else { return false };
        to.push((std::mem::replace(lists, l), std::mem::replace(active, a)));
        true
    }
}

pub fn parse_m3u(text: &str, base: &Path) -> Vec<PathBuf> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.contains("://"))
        .map(|l| base.join(l))
        .collect()
}

pub fn write_m3u(items: &[Item]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for i in items {
        let t = &i.track;
        let title = Format::new("[%artist% - ]%title%").eval(t, &Env::default());
        out += &format!("#EXTINF:{},{}\n{}\n", t.duration.round(), title.replace('\n', " "), t.path.display());
    }
    out
}

/// Audio files under the given files, folders and M3U playlists, in natural order.
pub fn collect_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        let is_m3u = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("m3u") || e.eq_ignore_ascii_case("m3u8"));
        if p.is_dir() {
            let mut found: Vec<PathBuf> = walkdir::WalkDir::new(p)
                .follow_links(true)
                .into_iter()
                .filter_map(|e| Some(e.ok()?.path().to_owned()))
                .filter(|p| crate::track::is_audio(p) && p.is_file())
                .collect();
            found.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
            out.extend(found);
        } else if is_m3u {
            if let Ok(bytes) = std::fs::read(p) {
                let base = p.parent().unwrap_or(Path::new("/"));
                out.extend(parse_m3u(&String::from_utf8_lossy(&bytes), base));
            }
        } else if crate::track::is_audio(p) {
            out.push(p.clone());
        }
    }
    out
}

/// Reads many files in parallel, reusing known tracks that have not changed on disk.
pub fn read_tracks(
    files: Vec<PathBuf>,
    known: &HashMap<PathBuf, Arc<Track>>,
    progress: &AtomicU64,
) -> Vec<Arc<Track>> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let size = files.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        let jobs: Vec<_> = files
            .chunks(size)
            .map(|chunk| {
                s.spawn(move || {
                    chunk
                        .iter()
                        .map(|p| {
                            progress.fetch_add(1, Relaxed);
                            match known.get(p) {
                                Some(t) if (t.size, t.mtime) == crate::track::stat(p) => t.clone(),
                                _ => Arc::new(Track::read(p)),
                            }
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> Playlist {
        let mut p = Playlist::new("t");
        p.insert(0, (0..n).map(|i| {
            let mut t = Track { path: format!("/{i}.mp3").into(), ..Default::default() };
            t.tags.insert("TITLE".into(), vec![format!("t{i}")]);
            t.tags.insert("ALBUM".into(), vec![format!("a{}", i / 3)]);
            Arc::new(t)
        }));
        p
    }

    fn titles(p: &Playlist) -> String {
        p.items.iter().map(|i| i.track.tag("TITLE").unwrap()[1..].to_owned()).collect()
    }

    #[test]
    fn moving_a_scattered_selection() {
        for (to, want) in [(0, "1402356"), (4, "0231456"), (7, "0235614")] {
            let mut p = list(7);
            p.selected = BTreeSet::from([1, 4]);
            p.move_selected(to);
            assert_eq!(titles(&p), want, "to {to}");
            assert_eq!(p.selected_tracks().len(), 2);
        }
    }

    #[test]
    fn remove_crop_sort_undo() {
        let mut lists = vec![list(12)];
        let mut active = 0;
        let mut h = History::default();
        h.record(&lists, active);
        lists[0].selected = BTreeSet::from([0, 2, 11]);
        lists[0].crop();
        assert_eq!(titles(&lists[0]), "0211");
        lists[0].selected.clear();
        lists[0].sort("%title%", true);
        assert_eq!(titles(&lists[0]), "1120");
        assert!(h.step(&mut lists, &mut active, false));
        assert_eq!(lists[0].items.len(), 12);
        assert!(h.step(&mut lists, &mut active, true));
        assert_eq!(titles(&lists[0]), "1120");
    }

    #[test]
    fn shuffle_visits_everything_and_reverses() {
        let p = list(9);
        for order in [Order::ShuffleTracks, Order::ShuffleAlbums] {
            let mut at = p.step(order, None, false, true, 42).unwrap();
            let mut seen = vec![at];
            for _ in 1..9 {
                at = p.step(order, Some(at), false, true, 42).unwrap();
                seen.push(at);
            }
            assert_eq!(seen.iter().collect::<HashSet<_>>().len(), 9);
            assert_eq!(p.step(order, Some(at), true, false, 42), Some(seen[7]));
            if order == Order::ShuffleAlbums {
                assert!(seen.chunks(3).all(|c| c[1] == c[0] + 1 && c[2] == c[0] + 2));
            }
        }
    }

    #[test]
    fn linear_orders() {
        let p = list(3);
        assert_eq!(p.step(Order::Default, Some(2), false, true, 0), None);
        assert_eq!(p.step(Order::RepeatPlaylist, Some(2), false, true, 0), Some(0));
        assert_eq!(p.step(Order::RepeatTrack, Some(1), false, true, 0), Some(1));
        assert_eq!(p.step(Order::RepeatTrack, Some(1), false, false, 0), Some(2));
    }

    #[test]
    fn m3u_round_trip() {
        let p = list(2);
        let paths = parse_m3u(&write_m3u(&p.items), Path::new("/x"));
        assert_eq!(paths, [PathBuf::from("/0.mp3"), "/1.mp3".into()]);
        assert_eq!(parse_m3u("a/b.mp3\r\n#c\nhttp://x/y", Path::new("/m")), [PathBuf::from("/m/a/b.mp3")]);
    }
}
