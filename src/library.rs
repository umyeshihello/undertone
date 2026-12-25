//! The media library: scanning, and the tree shown in the sidebar.

use crate::query::Query;
use crate::titlefmt::{Env, Format};
use crate::track::Track;
use crate::util::natural_cmp;
use std::collections::HashSet;
use std::sync::Arc;

/// Tree layouts; `|` separates levels.
pub const VIEWS: &[(&str, &str)] = &[
    ("Artist / album", "$if2(%album artist%,Unknown artist)|[%year% · ]$if2(%album%,Unknown album)|[[%discnumber%-]%tracknumber%  ]%title%"),
    ("Album", "$if2(%album%,Unknown album)[ — %album artist%]|[[%discnumber%-]%tracknumber%  ]%title%"),
    ("Genre", "$if2(%genre%,No genre)|$if2(%album artist%,Unknown artist)|$if2(%album%,Unknown album)|[%tracknumber%  ]%title%"),
    ("Year", "$if2(%year%,No year)|$if2(%album artist%,Unknown artist) — $if2(%album%,Unknown album)|[%tracknumber%  ]%title%"),
    ("Folder", "%directoryname%|%filename_ext%"),
];

/// One visible line of the tree. `tracks` is a range into [`Tree::tracks`].
#[derive(Clone)]
pub struct Row {
    pub key: String,
    pub label: String,
    pub depth: usize,
    pub leaf: bool,
    pub open: bool,
    pub tracks: std::ops::Range<usize>,
}

#[derive(Default)]
pub struct Tree {
    paths: Vec<Vec<String>>,
    pub tracks: Vec<Arc<Track>>,
}

impl Tree {
    pub fn build(tracks: &[Arc<Track>], pattern: &str, query: &Query) -> Tree {
        let format = Format::new(pattern);
        let mut all: Vec<(Vec<String>, Arc<Track>)> = tracks
            .iter()
            .filter(|t| query.matches(t))
            .map(|t| {
                let text = format.eval(t, &Env::default());
                (text.split('|').map(|s| s.trim().to_owned()).collect(), t.clone())
            })
            .collect();
        all.sort_by(|(a, ta), (b, tb)| {
            a.iter()
                .zip(b)
                .map(|(x, y)| natural_cmp(x, y).then_with(|| x.cmp(y)))
                .find(|o| o.is_ne())
                .unwrap_or_else(|| a.len().cmp(&b.len()).then_with(|| ta.path.cmp(&tb.path)))
        });
        let (paths, tracks) = all.into_iter().unzip();
        Tree { paths, tracks }
    }

    pub fn rows(&self, open: &HashSet<String>, open_all: bool) -> Vec<Row> {
        let mut out = Vec::new();
        self.level(0..self.paths.len(), 0, "", open, open_all, &mut out);
        out
    }

    fn level(
        &self,
        range: std::ops::Range<usize>,
        depth: usize,
        parent: &str,
        open: &HashSet<String>,
        open_all: bool,
        out: &mut Vec<Row>,
    ) {
        let mut at = range.start;
        while at < range.end {
            let Some(label) = self.paths[at].get(depth) else {
                at += 1;
                continue;
            };
            let leaf = self.paths[at].len() == depth + 1;
            let mut end = at + 1;
            // Leaves stay separate, so two tracks with the same title both show.
            while !leaf && end < range.end && self.paths[end].get(depth) == Some(label) {
                end += 1;
            }
            let key = format!("{parent}|{label}");
            let is_open = !leaf && (open_all || open.contains(&key));
            out.push(Row {
                key: key.clone(),
                label: label.clone(),
                depth,
                leaf,
                open: is_open,
                tracks: at..end,
            });
            if is_open {
                self.level(at..end, depth + 1, &key, open, open_all, out);
            }
            at = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_groups_and_expands() {
        let tracks: Vec<_> = [("B", "x", "2"), ("A", "y", "1"), ("B", "x", "10"), ("B", "x", "1")]
            .iter()
            .map(|(artist, album, n)| {
                let mut t = Track::default();
                for (k, v) in [("ARTIST", artist), ("ALBUM", album), ("TRACKNUMBER", n), ("TITLE", n)] {
                    t.tags.insert(k.into(), vec![v.to_string()]);
                }
                Arc::new(t)
            })
            .collect();
        let tree = Tree::build(&tracks, VIEWS[0].1, &Query::All);
        let closed = tree.rows(&HashSet::new(), false);
        assert_eq!(closed.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(closed[1].tracks, 1..4);
        let open = tree.rows(&HashSet::from(["|B".into(), "|B|x".into()]), false);
        let labels: Vec<_> = open.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["A", "B", "x", "01  1", "02  2", "10  10"]);
        let found = Tree::build(&tracks, VIEWS[0].1, &Query::parse("artist IS a"));
        assert_eq!(found.tracks.len(), 1);
    }
}
