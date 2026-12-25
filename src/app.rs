//! Application state and behaviour. Drawing lives in `view.rs` and `dialogs.rs`.

use crate::audio::{Command, Engine, Event, Source};
use crate::dialogs::Dialog;
use crate::library::{Row, Tree, VIEWS};
use crate::playlist::{self, History, Item, Order, Playlist, fresh_id};
use crate::query::Query;
use crate::state::{self, COLUMNS, Column, Layout, Library, Settings};
use crate::theme::Theme;
use crate::titlefmt::{Env, Format};
use crate::track::{self, GainMode, Track};
use crate::widgets::{InputEvent, TextInput};
use gpui::*;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub const BARS: usize = 72;

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    PlayPause,
    Stop,
    Prev,
    Next,
    Random,
    StopAfter,
    SetOrder(Order),
    Volume(f32),
    Mute,
    SeekBy(f64),
    PlaySelected,
    Queue,
    Unqueue,
    ToggleCursorFollows,
    TogglePlaybackFollows,
    AddFiles,
    AddFolder,
    AddPath,
    LoadList,
    SaveList,
    NewList,
    RenameList(usize),
    CloseList(usize),
    Undo,
    Redo,
    SelectAll,
    Remove,
    Crop,
    Clear,
    Dedupe,
    Sort(&'static str),
    Shuffle,
    Reverse,
    Properties,
    Reveal,
    ShowPlaying,
    LibraryFolder,
    LibraryPath,
    Rescan,
    View(usize),
    SendTree,
    AddTree,
    NewFromTree,
    TreeProperties,
    Search,
    Gain(GainMode),
    Palette(usize),
    Roomy,
    Layout(Layout),
    Column(&'static str),
    Preferences,
    About,
    Quit,
}

#[derive(Clone)]
pub struct Playing {
    pub list: u64,
    pub uid: u64,
    pub track: Arc<Track>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Area {
    Seek,
    Volume,
    Preamp,
    Eq(usize),
    Menu(usize),
    Order,
    View,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Drag {
    Slider(Area),
    Sidebar,
    SidebarRight,
    Column { ix: usize, from: Pixels, width: f32, sign: f32 },
}

pub enum DisplayRow {
    Group { label: SharedString, first: usize, count: usize },
    Track(usize),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pane {
    List,
    Tree,
}

pub enum MenuRow {
    Item { label: String, keys: &'static str, cmd: Cmd, on: bool, enabled: bool },
    Heading(&'static str),
    Line,
}

pub struct Menu {
    pub at: Point<Pixels>,
    pub bar: Option<usize>,
    pub rows: Vec<MenuRow>,
}

pub struct Player {
    pub engine: Engine,
    pub focus: FocusHandle,
    pub settings: Settings,
    pub lists: Vec<Playlist>,
    pub active: usize,
    history: History,
    pub library: Library,
    pub tree: Tree,
    pub rows: Vec<Row>,
    pub open: HashSet<String>,
    pub tree_selected: BTreeSet<usize>,
    pub tree_cursor: usize,
    pub search: Entity<TextInput>,
    pub display: Vec<DisplayRow>,
    pub list_scroll: UniformListScrollHandle,
    pub tree_scroll: UniformListScrollHandle,
    pub pane: Pane,
    pub sort: Option<(usize, bool)>,

    pub playing: Option<Playing>,
    pub paused: bool,
    pub stop_after: bool,
    pub muted: bool,
    pub queue: VecDeque<(u64, u64)>,
    sources: HashMap<u64, Playing>,
    issued: u64,
    issued_as_next: bool,
    failures: usize,
    seed: u64,

    /// Window size and column shrink factor, as of the last frame.
    pub width: f32,
    pub height: f32,
    pub column_scale: f32,
    pub drag: Option<Drag>,
    pub seek_preview: Option<f64>,
    pub areas: Rc<RefCell<HashMap<Area, Bounds<Pixels>>>>,
    pub menu: Option<Menu>,
    pub dialog: Option<Dialog>,
    pub status: Option<(String, Instant)>,
    pub output: String,
    pub busy: Option<(&'static str, Arc<AtomicU64>)>,
    jobs: usize,
    pub art: Option<Arc<Image>>,
    art_path: Option<PathBuf>,
    pub spectrum: Vec<f32>,
    planner: rustfft::FftPlanner<f32>,
    dirty: bool,
    saved_at: Instant,
    title: String,
    _subscriptions: Vec<Subscription>,
}

impl Player {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, loaded: state::Loaded) -> Self {
        let state::Loaded { settings, active, playlists, library } = loaded;
        let theme = Theme::get(settings.palette);
        let search = cx.new(|cx| TextInput::new("", "Search library", theme, cx));
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::Changed => {
                    this.rebuild_tree(cx);
                    cx.notify();
                }
                InputEvent::Submit => {
                    if !this.tree.tracks.is_empty() {
                        let tracks = this.tree.tracks.clone();
                        this.replace_named("Search results", tracks, cx);
                    }
                    window.focus(&this.focus, cx);
                }
                InputEvent::Cancel => {
                    this.search.update(cx, |s, cx| s.set_text("", cx));
                    window.focus(&this.focus, cx);
                }
            }),
            cx.observe_window_bounds(window, |this, window, _| {
                let b = window.bounds();
                this.settings.window = Some([b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from));
                this.dirty = true;
            }),
            cx.on_app_quit(|this, _| {
                this.save();
                async {}
            }),
        ];
        let mut this = Player {
            engine: Engine::start(settings.device.clone()),
            focus: cx.focus_handle(),
            settings,
            lists: playlists,
            active,
            history: History::default(),
            library,
            tree: Tree::default(),
            rows: Vec::new(),
            open: HashSet::new(),
            tree_selected: BTreeSet::new(),
            tree_cursor: 0,
            search,
            display: Vec::new(),
            list_scroll: UniformListScrollHandle::new(),
            tree_scroll: UniformListScrollHandle::new(),
            pane: Pane::List,
            sort: None,
            playing: None,
            paused: false,
            stop_after: false,
            muted: false,
            queue: VecDeque::new(),
            sources: HashMap::new(),
            issued: 0,
            issued_as_next: false,
            failures: 0,
            seed: rand::random(),
            width: 1180.0,
            height: 760.0,
            column_scale: 1.0,
            drag: None,
            seek_preview: None,
            areas: Default::default(),
            menu: None,
            dialog: None,
            status: None,
            output: String::new(),
            busy: None,
            jobs: 0,
            art: None,
            art_path: None,
            spectrum: vec![0.0; BARS],
            planner: rustfft::FftPlanner::new(),
            dirty: false,
            saved_at: Instant::now(),
            title: String::new(),
            _subscriptions: subscriptions,
        };
        this.apply_volume();
        this.apply_eq();
        this.rebuild_tree(cx);
        this.refresh_list();
        this.scroll_to_cursor();
        window.focus(&this.focus, cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                if this.update_in(cx, |this, window, cx| this.tick(window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        if !this.library.folders.is_empty() {
            this.run(Cmd::Rescan, window, cx);
        }
        this
    }

    pub fn theme(&self) -> Theme {
        Theme::get(self.settings.palette)
    }

    pub fn list(&self) -> &Playlist {
        &self.lists[self.active]
    }

    pub fn list_mut(&mut self) -> &mut Playlist {
        &mut self.lists[self.active]
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.status = Some((text.into(), Instant::now()));
    }

    /// Columns as shown. One always stretches, even if the user hid the one that normally does.
    pub fn shown_columns(&self) -> Vec<Column> {
        let mut columns = self.settings.columns.clone();
        if columns.iter().all(|c| c.width > 0.0)
            && let Some(i) = columns.iter().position(|c| !c.right).or(columns.len().checked_sub(1))
        {
            columns[i].width = 0.0;
        }
        columns
    }

    // ---- periodic work -------------------------------------------------------------------

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut redraw = self.busy.is_some();
        while let Ok(e) = self.engine.events.try_recv() {
            self.on_event(e, cx);
            redraw = true;
        }
        if self.status.as_ref().is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(6)) {
            self.status = None;
            redraw = true;
        }
        let audible = self.playing.is_some() && !self.paused;
        if audible || self.spectrum.iter().any(|v| *v > 0.004) {
            let rate = self.engine.shared.rate.load(Relaxed) as f32;
            let now = if audible {
                self.engine.shared.tap.spectrum(BARS, rate, &mut self.planner)
            } else {
                vec![0.0; BARS]
            };
            for (shown, v) in self.spectrum.iter_mut().zip(now) {
                *shown = if v > *shown { v } else { *shown * 0.86 + v * 0.14 };
            }
            redraw = true;
        }
        let title = match &self.playing {
            Some(p) => {
                let name = Format::new(&self.settings.now_playing).eval(&p.track, &Env::default());
                format!("{name} — Undertone")
            }
            None => "Undertone".into(),
        };
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        self.update_art(cx);
        if self.dirty && self.saved_at.elapsed() > Duration::from_secs(10) {
            self.save();
        }
        if redraw {
            cx.notify();
        }
    }

    pub fn save(&mut self) {
        self.dirty = false;
        self.saved_at = Instant::now();
        let r = state::save_state(&state::dir(), &self.settings, self.active, &self.lists, &self.library.tracks);
        if let Err(e) = r {
            self.say(format!("Could not save settings: {e}"));
        }
    }

    pub fn touch(&mut self) {
        self.dirty = true;
    }

    /// Shows the cover of the playing track, or of the cursor's when stopped.
    fn update_art(&mut self, cx: &mut Context<Self>) {
        let list = self.list();
        let path = self
            .playing
            .as_ref()
            .map(|p| &p.track)
            .or_else(|| list.items.get(list.cursor).map(|i| &i.track))
            .map(|t| t.path.clone());
        if path == self.art_path {
            return;
        }
        self.art_path = path.clone();
        let Some(path) = path else {
            self.art = None;
            return;
        };
        let wanted = path.clone();
        let load = cx.background_executor().spawn(async move {
            let bytes = track::artwork(&path)?;
            let format = match bytes.get(..4)? {
                [0x89, b'P', b'N', b'G'] => ImageFormat::Png,
                [0xff, 0xd8, ..] => ImageFormat::Jpeg,
                b"RIFF" => ImageFormat::Webp,
                b"GIF8" => ImageFormat::Gif,
                [b'B', b'M', ..] => ImageFormat::Bmp,
                _ => return None,
            };
            Some(Arc::new(Image::from_bytes(format, bytes)))
        });
        cx.spawn(async move |this, cx| {
            let art = load.await;
            this.update(cx, |this, cx| {
                if this.art_path.as_ref() == Some(&wanted) {
                    this.art = art;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- playback ------------------------------------------------------------------------

    fn on_event(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Started(id) => {
                self.failures = 0;
                if let Some(p) = self.sources.get(&id).cloned() {
                    self.sources.retain(|k, _| *k >= id);
                    if self.settings.cursor_follows_playback {
                        self.reveal(p.list, p.uid);
                    }
                    self.playing = Some(p);
                }
            }
            Event::NeedNext(id) if id == self.issued => {
                let next = if std::mem::take(&mut self.stop_after) { None } else { self.pick(false, true) };
                let source = next.map(|p| self.issue(p, true));
                self.engine.send(Command::Next(source));
            }
            Event::NeedNext(_) => {}
            Event::Failed(id, why) => {
                let Some(p) = self.sources.get(&id).cloned() else { return };
                let name = p.track.field("FILENAME_EXT").unwrap_or_default();
                self.say(format!("Cannot play {name}: {why}"));
                if id != self.issued {
                    return;
                }
                self.failures += 1;
                let chained = self.issued_as_next;
                // Step on from the broken track, but never loop over a list of broken ones.
                let next = (self.failures <= self.list_by_id(p.list).map_or(0, |l| l.items.len()))
                    .then(|| self.pick_from(Some((p.list, p.uid)), false, false))
                    .flatten();
                if chained {
                    let source = next.map(|p| self.issue(p, true));
                    self.engine.send(Command::Next(source));
                } else if let Some(next) = next {
                    self.start(next);
                } else {
                    self.playing = None;
                }
            }
            Event::Damaged(_, why) => self.say(format!("Track ended early: {why}")),
            Event::Finished => {
                self.playing = None;
                self.paused = false;
            }
            Event::Output(name) => self.output = name,
        }
        cx.notify();
    }

    pub fn list_by_id(&self, id: u64) -> Option<&Playlist> {
        self.lists.iter().find(|l| l.id == id)
    }

    fn pick(&mut self, back: bool, auto: bool) -> Option<Playing> {
        // The last issued source, not the audible one: near a transition they differ.
        let from = self
            .sources
            .get(&self.issued)
            .filter(|_| auto)
            .or(self.playing.as_ref())
            .map(|p| (p.list, p.uid));
        self.pick_from(from, back, auto)
    }

    /// Chooses what plays next: the queue, then the cursor if asked to, then the order.
    fn pick_from(&mut self, from: Option<(u64, u64)>, back: bool, auto: bool) -> Option<Playing> {
        let resolve = |this: &Self, list: u64, uid: u64| {
            let l = this.list_by_id(list)?;
            let track = l.items[l.index_of(uid)?].track.clone();
            Some(Playing { list, uid, track })
        };
        if !back {
            while let Some((list, uid)) = self.queue.pop_front() {
                if let Some(p) = resolve(self, list, uid) {
                    return Some(p);
                }
            }
            if self.settings.playback_follows_cursor {
                let l = self.list();
                if let Some(i) = l.items.get(l.cursor)
                    && from != Some((l.id, i.uid))
                {
                    return resolve(self, l.id, i.uid);
                }
            }
        }
        let list = from.and_then(|f| self.list_by_id(f.0)).unwrap_or(self.list());
        let at = from.and_then(|f| list.index_of(f.1));
        let ix = list.step(self.settings.order, at, back, auto, self.seed)?;
        let item = &list.items[ix];
        Some(Playing { list: list.id, uid: item.uid, track: item.track.clone() })
    }

    fn issue(&mut self, p: Playing, chained: bool) -> Source {
        let id = fresh_id();
        let source = Source {
            id,
            path: p.track.path.clone(),
            gain: p.track.replaygain(self.settings.gain_mode, self.settings.preamp_db),
        };
        self.sources.insert(id, p);
        self.issued = id;
        self.issued_as_next = chained;
        source
    }

    fn start(&mut self, p: Playing) {
        self.start_at(p, 0.0);
    }

    fn start_at(&mut self, p: Playing, at: f64) {
        self.playing = Some(p.clone());
        self.paused = false;
        let source = self.issue(p, false);
        self.engine.send(Command::Play(source, at));
    }

    pub fn play_index(&mut self, ix: usize) {
        let l = self.list();
        if let Some(i) = l.items.get(ix) {
            let p = Playing { list: l.id, uid: i.uid, track: i.track.clone() };
            self.failures = 0;
            self.start(p);
        }
    }

    fn stop(&mut self) {
        self.engine.send(Command::Stop);
        self.issued = 0;
        self.playing = None;
        self.paused = false;
    }

    pub fn seek_to(&mut self, secs: f64) {
        let Some(p) = &self.playing else { return };
        let to = secs.clamp(0.0, (p.track.duration - 0.2).max(0.0));
        // The successor may already be queued in the engine; restarting this track makes it
        // the last issued source again, so the right NeedNext is answered.
        let (p, paused) = (p.clone(), self.paused);
        self.start_at(p, to);
        if paused {
            self.paused = true;
            self.engine.send(Command::Pause(true));
        }
    }

    pub fn apply_volume(&self) {
        self.engine.set_volume_db(if self.muted { -100.0 } else { self.settings.volume_db });
    }

    pub fn apply_eq(&self) {
        self.engine.set_eq(if self.settings.eq_on { self.settings.eq } else { [0.0; 10] });
    }

    // ---- playlists -----------------------------------------------------------------------

    /// Recomputes the grouped rows after any change to the visible playlist.
    pub fn refresh_list(&mut self) {
        let format = Format::new(&self.settings.group);
        let grouped = !self.settings.group.trim().is_empty();
        let mut rows: Vec<DisplayRow> = Vec::new();
        let mut header: Option<usize> = None;
        for (i, item) in self.list().items.iter().enumerate() {
            if grouped {
                let text = format.eval(&item.track, &Env::default());
                match header.map(|h| &mut rows[h]) {
                    Some(DisplayRow::Group { label, count, .. }) if *label == text => *count += 1,
                    _ => {
                        header = Some(rows.len());
                        rows.push(DisplayRow::Group { label: text.into(), first: i, count: 1 });
                    }
                }
            }
            rows.push(DisplayRow::Track(i));
        }
        self.display = rows;
    }

    pub fn changed(&mut self) {
        self.refresh_list();
        self.touch();
    }

    pub fn edit(&mut self, f: impl FnOnce(&mut Playlist)) {
        self.history.record(&self.lists, self.active);
        f(&mut self.lists[self.active]);
        self.changed();
    }

    pub fn scroll_to_cursor(&mut self) {
        let cursor = self.list().cursor;
        if let Some(row) = self.display.iter().position(|r| matches!(r, DisplayRow::Track(i) if *i == cursor)) {
            // Bring a group's heading along with its first track.
            let row = if row == 1 { 0 } else { row };
            self.list_scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    pub fn activate(&mut self, ix: usize) {
        if ix < self.lists.len() {
            self.active = ix;
            self.sort = None;
            self.changed();
            self.scroll_to_cursor();
        }
    }

    fn reveal(&mut self, list: u64, uid: u64) {
        let Some(li) = self.lists.iter().position(|l| l.id == list) else { return };
        let Some(ix) = self.lists[li].index_of(uid) else { return };
        if li != self.active {
            self.activate(li);
        }
        self.list_mut().select(ix, false, false);
        self.scroll_to_cursor();
    }

    fn unused_name(&self) -> String {
        (1..)
            .map(|n| format!("Playlist {n}"))
            .find(|n| self.lists.iter().all(|l| l.name != *n))
            .unwrap_or_default()
    }

    pub fn new_list(&mut self, name: Option<String>, tracks: Vec<Arc<Track>>) {
        self.history.record(&self.lists, self.active);
        let mut l = Playlist::new(name.unwrap_or_else(|| self.unused_name()));
        l.insert(0, tracks);
        l.selected.clear();
        self.lists.push(l);
        self.activate(self.lists.len() - 1);
    }

    fn replace_named(&mut self, name: &str, tracks: Vec<Arc<Track>>, cx: &mut Context<Self>) {
        match self.lists.iter().position(|l| l.name == name) {
            Some(ix) => {
                self.activate(ix);
                self.edit(|l| {
                    l.items.clear();
                    l.insert(0, tracks);
                    l.selected.clear();
                });
                self.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            None => self.new_list(Some(name.into()), tracks),
        }
        self.pane = Pane::List;
        cx.notify();
    }

    fn step_undo(&mut self, redo: bool) {
        if self.history.step(&mut self.lists, &mut self.active, redo) {
            self.changed();
        } else {
            self.say(if redo { "Nothing to redo" } else { "Nothing to undo" });
        }
    }

    pub fn copy_selected_to(&mut self, to: usize) {
        if to == self.active || to >= self.lists.len() {
            return;
        }
        let tracks = self.list().selected_tracks();
        self.history.record(&self.lists, self.active);
        let end = self.lists[to].items.len();
        self.lists[to].insert(end, tracks);
        self.say(format!("Copied to “{}”", self.lists[to].name));
        self.touch();
    }

    // ---- library -------------------------------------------------------------------------

    pub fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let query = Query::parse(self.search.read(cx).text());
        let pattern = VIEWS.get(self.settings.view).unwrap_or(&VIEWS[0]).1;
        self.tree = Tree::build(&self.library.tracks, pattern, &query);
        self.refresh_rows(cx);
        self.tree_selected.clear();
        self.tree_cursor = 0;
    }

    pub fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        // A narrow search opens the tree so that its hits are visible at once.
        let searching = !self.search.read(cx).text().trim().is_empty();
        self.rows = self.tree.rows(&self.open, searching && self.tree.tracks.len() <= 200);
    }

    pub fn toggle_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).filter(|r| !r.leaf) else { return };
        if !self.open.remove(&row.key) {
            self.open.insert(row.key.clone());
        }
        self.refresh_rows(cx);
        self.tree_selected = BTreeSet::from([ix]);
        self.tree_cursor = ix;
    }

    pub fn tree_tracks(&self) -> Vec<Arc<Track>> {
        let picked: BTreeSet<usize> = self
            .tree_selected
            .iter()
            .filter_map(|i| self.rows.get(*i))
            .flat_map(|r| r.tracks.clone())
            .collect();
        picked.into_iter().map(|i| self.tree.tracks[i].clone()).collect()
    }

    fn known(&self) -> HashMap<PathBuf, Arc<Track>> {
        let loose = self.lists.iter().flat_map(|l| &l.items).map(|i| &i.track);
        loose.chain(&self.library.tracks).map(|t| (t.path.clone(), t.clone())).collect()
    }

    /// Runs file work off the UI thread and shows its progress in the status bar.
    fn job<R: Send + 'static>(
        &mut self,
        label: &'static str,
        cx: &mut Context<Self>,
        work: impl FnOnce(&AtomicU64) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
    ) {
        let progress = Arc::new(AtomicU64::new(0));
        self.busy = Some((label, progress.clone()));
        self.jobs += 1;
        let task = cx.background_executor().spawn(async move { work(&progress) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.jobs -= 1;
                if this.jobs == 0 {
                    this.busy = None;
                }
                done(this, r, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds files, folders or M3U playlists to a playlist, at `at` or at its end.
    pub fn add_paths(&mut self, paths: Vec<PathBuf>, at: Option<usize>, cx: &mut Context<Self>) {
        let known = self.known();
        let list = self.list().id;
        self.job(
            "Reading",
            cx,
            move |n| playlist::read_tracks(playlist::collect_files(&paths), &known, n),
            move |this, tracks, _| {
                if tracks.is_empty() {
                    this.say("No playable files found there");
                    return;
                }
                let Some(ix) = this.lists.iter().position(|l| l.id == list) else { return };
                this.history.record(&this.lists, this.active);
                this.say(format!("Added {}", count(tracks.len(), "track")));
                let at = at.unwrap_or(this.lists[ix].items.len());
                this.lists[ix].insert(at, tracks);
                this.changed();
            },
        );
    }

    pub fn load_m3u(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let known = self.known();
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        self.job(
            "Reading",
            cx,
            move |n| playlist::read_tracks(playlist::collect_files(&[path]), &known, n),
            move |this, tracks, _| {
                if tracks.is_empty() {
                    this.say("That playlist is empty or unreadable");
                } else {
                    this.new_list(name, tracks);
                }
            },
        );
    }

    pub fn add_library_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !path.is_dir() {
            self.say(format!("{} is not a folder", path.display()));
            return;
        }
        if !self.library.folders.contains(&path) {
            self.library.folders.push(path);
        }
        self.rescan(cx);
    }

    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        let known = self.known();
        let folders = self.library.folders.clone();
        // An unmounted drive must not wipe its tracks from the library.
        let missing: Vec<PathBuf> = folders.iter().filter(|f| !f.is_dir()).cloned().collect();
        let scanned = folders.clone();
        self.job(
            "Scanning library",
            cx,
            move |n| {
                let mut files = playlist::collect_files(&folders);
                files.sort();
                files.dedup();
                playlist::read_tracks(files, &known, n)
            },
            move |this, mut tracks, cx| {
                if this.library.folders != scanned {
                    return; // A newer scan is on its way.
                }
                let kept = this.library.tracks.iter().filter(|t| missing.iter().any(|m| t.path.starts_with(m)));
                tracks.extend(kept.cloned());
                if !missing.is_empty() {
                    this.say(format!("{} not available; kept what was known", count(missing.len(), "library folder")));
                }
                this.library.tracks = tracks;
                this.save_library();
                this.adopt(cx);
            },
        );
    }

    fn save_library(&mut self) {
        if let Err(e) = state::save_library(&state::dir(), &self.library) {
            self.say(format!("Could not save the library: {e}"));
        }
    }

    /// Makes playlists share the library's current metadata.
    fn adopt(&mut self, cx: &mut Context<Self>) {
        let fresh: HashMap<&PathBuf, &Arc<Track>> = self.library.tracks.iter().map(|t| (&t.path, t)).collect();
        let update = |item: &mut Item| {
            if let Some(t) = fresh.get(&item.track.path) {
                item.track = (*t).clone();
            }
        };
        self.lists.iter_mut().flat_map(|l| &mut l.items).for_each(update);
        self.rebuild_tree(cx);
        self.changed();
    }

    pub fn write_tags(&mut self, files: Vec<PathBuf>, changes: Vec<(String, String)>, cx: &mut Context<Self>) {
        if changes.is_empty() {
            return;
        }
        // Rewriting a file under the decoder would corrupt playback, so step aside meanwhile.
        let resume = self
            .playing
            .clone()
            .filter(|p| files.contains(&p.track.path))
            .map(|p| (p, self.engine.position(), self.paused));
        if resume.is_some() {
            self.stop();
        }
        self.job(
            "Writing tags",
            cx,
            move |n| {
                files
                    .into_iter()
                    .map(|f| {
                        let r = track::write_tags(&f, &changes).map_err(|e| format!("{e:#}"));
                        n.fetch_add(1, Relaxed);
                        (Arc::new(Track::read(&f)), r)
                    })
                    .collect::<Vec<_>>()
            },
            move |this, results, cx| {
                let failed: Vec<&String> = results.iter().filter_map(|(_, r)| r.as_ref().err()).collect();
                let ok = results.len() - failed.len();
                match failed.first() {
                    Some(e) => this.say(format!("{} not updated: {e}", count(failed.len(), "file"))),
                    None => this.say(format!("Updated {}", count(ok, "file"))),
                }
                let fresh: HashMap<PathBuf, Arc<Track>> =
                    results.into_iter().map(|(t, _)| (t.path.clone(), t)).collect();
                let swap = |t: &mut Arc<Track>| {
                    if let Some(new) = fresh.get(&t.path) {
                        *t = new.clone();
                    }
                };
                this.library.tracks.iter_mut().for_each(swap);
                this.lists.iter_mut().flat_map(|l| &mut l.items).for_each(|i| swap(&mut i.track));
                this.save_library();
                this.rebuild_tree(cx);
                this.changed();
                if let Some((mut p, at, paused)) = resume.filter(|_| this.playing.is_none()) {
                    swap(&mut p.track);
                    this.start_at(p, at);
                    if paused {
                        this.paused = true;
                        this.engine.send(Command::Pause(true));
                    }
                }
            },
        );
    }

    // ---- commands ------------------------------------------------------------------------

    fn pick_paths(
        &mut self,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        fallback: Cmd,
        then: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Context<Self>) + 'static,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files, directories: !files, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let r = rx.await;
            this.update_in(cx, |this, window, cx| match r {
                Ok(Ok(Some(paths))) => then(this, paths, cx),
                Ok(Ok(None)) => {}
                // No system file dialog, as on minimal Linux desktops: ask for a path instead.
                _ => this.run(fallback, window, cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn run(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match cmd {
            Cmd::PlayPause => {
                if self.playing.is_some() {
                    self.paused = !self.paused;
                    self.engine.send(Command::Pause(self.paused));
                } else {
                    self.play_index(self.list().cursor);
                }
            }
            Cmd::Stop => self.stop(),
            Cmd::Prev | Cmd::Next => {
                self.failures = 0;
                match self.pick(cmd == Cmd::Prev, false) {
                    Some(p) => self.start(p),
                    None if cmd == Cmd::Next => self.stop(),
                    None => self.seek_to(0.0),
                }
            }
            Cmd::Random => {
                let n = self.list().items.len();
                if n > 0 {
                    self.play_index(rand::random_range(0..n));
                }
            }
            Cmd::StopAfter => self.stop_after = !self.stop_after,
            Cmd::SetOrder(o) => {
                self.settings.order = o;
                self.seed = rand::random();
                self.touch();
            }
            Cmd::Volume(d) => {
                self.settings.volume_db = (self.settings.volume_db + d).clamp(-60.0, 0.0);
                self.muted = false;
                self.apply_volume();
                self.touch();
            }
            Cmd::Mute => {
                self.muted = !self.muted;
                self.apply_volume();
            }
            Cmd::SeekBy(d) => self.seek_to(self.engine.position() + d),
            Cmd::PlaySelected => self.play_index(self.list().cursor),
            Cmd::Queue => {
                let l = &self.lists[self.active];
                self.queue.extend(l.selected.iter().map(|i| (l.id, l.items[*i].uid)));
            }
            Cmd::Unqueue => {
                let l = &self.lists[self.active];
                let gone: HashSet<u64> = l.selected.iter().map(|i| l.items[*i].uid).collect();
                self.queue.retain(|(_, uid)| !gone.contains(uid));
            }
            Cmd::ToggleCursorFollows => {
                self.settings.cursor_follows_playback ^= true;
                self.touch();
            }
            Cmd::TogglePlaybackFollows => {
                self.settings.playback_follows_cursor ^= true;
                self.touch();
            }
            Cmd::AddFiles | Cmd::AddFolder => {
                self.pick_paths(cmd == Cmd::AddFiles, window, cx, Cmd::AddPath, |this, p, cx| this.add_paths(p, None, cx));
            }
            Cmd::LoadList => self.pick_paths(true, window, cx, Cmd::AddPath, |this, paths, cx| {
                paths.into_iter().for_each(|p| this.load_m3u(p, cx));
            }),
            Cmd::SaveList => self.save_list(window, cx),
            Cmd::AddPath => self.ask_path(false, window, cx),
            Cmd::LibraryPath => self.ask_path(true, window, cx),
            Cmd::LibraryFolder => self.pick_paths(false, window, cx, Cmd::LibraryPath, |this, paths, cx| {
                paths.into_iter().for_each(|p| this.add_library_folder(p, cx));
            }),
            Cmd::Rescan => {
                if self.library.folders.is_empty() {
                    self.say("Add a music folder to the library first");
                } else {
                    self.rescan(cx);
                }
            }
            Cmd::NewList => self.new_list(None, Vec::new()),
            Cmd::RenameList(ix) => self.ask_name(ix, window, cx),
            Cmd::CloseList(ix) => {
                if ix < self.lists.len() {
                    self.history.record(&self.lists, self.active);
                    self.say(format!("Closed “{}”. Undo brings it back.", self.lists[ix].name));
                    self.lists.remove(ix);
                    if self.lists.is_empty() {
                        self.lists.push(Playlist::new("Playlist 1"));
                    }
                    let active = if self.active > ix { self.active - 1 } else { self.active };
                    self.activate(active.min(self.lists.len() - 1));
                }
            }
            Cmd::Undo => self.step_undo(false),
            Cmd::Redo => self.step_undo(true),
            Cmd::SelectAll => self.list_mut().select_all(),
            Cmd::Remove if self.list().selected.is_empty() => {}
            Cmd::Remove => self.edit(|l| l.remove_selected()),
            Cmd::Crop if self.list().selected.is_empty() => {}
            Cmd::Crop => self.edit(|l| l.crop()),
            Cmd::Clear => self.edit(|l| {
                l.items.clear();
                l.selected.clear();
                l.cursor = 0;
            }),
            Cmd::Dedupe => {
                let before = self.list().items.len();
                self.edit(|l| l.remove_duplicates());
                let n = before - self.list().items.len();
                self.say(format!("Removed {}", count(n, "duplicate")));
            }
            Cmd::Sort(pattern) => self.edit(|l| l.sort(pattern, false)),
            Cmd::Shuffle => self.edit(|l| l.shuffle()),
            Cmd::Reverse => self.edit(|l| l.reverse()),
            Cmd::Properties => {
                let tracks = self.list().selected_tracks();
                self.show_properties(tracks, window, cx);
            }
            Cmd::TreeProperties => {
                let tracks = self.tree_tracks();
                self.show_properties(tracks, window, cx);
            }
            Cmd::Reveal => {
                if let Some(t) = self.list().selected_tracks().first() {
                    cx.reveal_path(&t.path);
                }
            }
            Cmd::ShowPlaying => {
                if let Some(p) = self.playing.clone() {
                    self.reveal(p.list, p.uid);
                }
            }
            Cmd::View(ix) => {
                self.settings.view = ix;
                self.open.clear();
                self.rebuild_tree(cx);
                self.touch();
            }
            Cmd::SendTree | Cmd::AddTree | Cmd::NewFromTree => {
                let tracks = self.tree_tracks();
                if tracks.is_empty() {
                    return;
                }
                match cmd {
                    Cmd::NewFromTree => {
                        let label = self.rows.get(self.tree_cursor).map(|r| r.label.clone());
                        self.new_list(label, tracks);
                    }
                    Cmd::AddTree => {
                        self.say(format!("Added {}", count(tracks.len(), "track")));
                        self.edit(|l| l.insert(l.items.len(), tracks));
                    }
                    _ => {
                        self.edit(|l| {
                            l.items.clear();
                            l.insert(0, tracks);
                            l.selected.clear();
                        });
                        self.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                }
            }
            Cmd::Search => {
                let focus = self.search.read(cx).focus.clone();
                window.focus(&focus, cx);
                self.search.update(cx, |s, cx| s.select_all(cx));
            }
            Cmd::Gain(mode) => {
                self.settings.gain_mode = mode;
                self.touch();
            }
            Cmd::Palette(p) => {
                self.settings.palette = p;
                let theme = self.theme();
                self.search.update(cx, |s, _| s.theme = theme);
                self.touch();
            }
            Cmd::Roomy => {
                self.settings.roomy ^= true;
                self.touch();
            }
            Cmd::Layout(l) => {
                self.settings.layout = l;
                self.touch();
            }
            Cmd::Column(name) => {
                let columns = &mut self.settings.columns;
                if let Some(i) = columns.iter().position(|c| c.title == name) {
                    // Without any column there would be no header left to bring one back.
                    if columns.len() > 1 {
                        columns.remove(i);
                    }
                } else if let Some(c) = Column::preset(name) {
                    // Goes where the preset order has it, relative to the columns already there.
                    let rank = |name: &str| COLUMNS.iter().position(|p| p.0 == name);
                    let at = columns.iter().position(|x| rank(&x.title) > rank(name)).unwrap_or(columns.len());
                    columns.insert(at, c);
                }
                self.sort = None;
                self.touch();
            }
            Cmd::Preferences => self.show_preferences(window, cx),
            Cmd::About => self.show_about(window, cx),
            Cmd::Quit => cx.quit(),
        }
        cx.notify();
    }

    fn save_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = playlist::write_m3u(&self.list().items);
        let name = format!("{}.m3u8", self.list().name.replace(['/', '\\'], "-"));
        let home = std::env::home_dir().unwrap_or_default();
        let fallback = home.join(&name);
        let rx = cx.prompt_for_new_path(&home, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            // The system dialog confirms overwriting. Without one, never overwrite.
            let (path, confirmed) = match rx.await {
                Ok(Ok(Some(p))) => (p, true),
                Ok(Ok(None)) => return,
                _ => (fallback, false),
            };
            let r = if !confirmed && path.exists() {
                Err(std::io::Error::other(format!("{} already exists", path.display())))
            } else {
                std::fs::write(&path, text)
            };
            this.update(cx, |this, cx| {
                match r {
                    Ok(()) => this.say(format!("Saved {}", path.display())),
                    Err(e) => this.say(format!("Could not save the playlist: {e}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Keyboard shortcuts. Text inputs consume their own keys first.
    pub fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let (ctrl, shift) = (k.modifiers.secondary(cx), k.modifiers.shift);
        if self.menu.is_some() && k.key == "escape" {
            self.menu = None;
            cx.notify();
            return;
        }
        if self.dialog.is_some() {
            match k.key.as_str() {
                "escape" => self.close_dialog(window, cx),
                "enter" => self.accept_dialog(window, cx),
                _ => {}
            }
            return;
        }
        let global = match (ctrl, shift, k.key.as_str()) {
            (true, false, "f") => Some(Cmd::Search),
            (true, false, "n") => Some(Cmd::NewList),
            (true, false, "w") => Some(Cmd::CloseList(self.active)),
            (true, false, "o") => Some(Cmd::AddFiles),
            (true, false, "l") => Some(Cmd::AddPath),
            (true, false, "s") => Some(Cmd::SaveList),
            (true, false, "p") => Some(Cmd::Preferences),
            (true, false, "q") => Some(Cmd::Quit),
            (true, false, "up") => Some(Cmd::Volume(1.0)),
            (true, false, "down") => Some(Cmd::Volume(-1.0)),
            (true, false, "right") => Some(Cmd::SeekBy(5.0)),
            (true, false, "left") => Some(Cmd::SeekBy(-5.0)),
            (true, false, "z") => Some(Cmd::Undo),
            (true, true, "z") | (true, false, "y") => Some(Cmd::Redo),
            _ => None,
        };
        if let Some(c) = global {
            self.run(c, window, cx);
            return;
        }
        if self.search.read(cx).focus.is_focused(window) || k.modifiers.alt || k.modifiers.platform && !ctrl {
            return;
        }
        let cmd = match (ctrl, shift, k.key.as_str()) {
            (false, false, "space") => Some(Cmd::PlayPause),
            (false, false, "x") => Some(Cmd::Stop),
            (false, false, "b") => Some(Cmd::Next),
            (false, false, "z") => Some(Cmd::Prev),
            (false, false, "m") => Some(Cmd::Mute),
            (false, false, "s") => Some(Cmd::StopAfter),
            (false, false, "q") => Some(Cmd::Queue),
            (false, true, "q") => Some(Cmd::Unqueue),
            (false, false, "g") => Some(Cmd::ShowPlaying),
            (false, false, "f2") => Some(Cmd::RenameList(self.active)),
            _ => None,
        };
        if let Some(c) = cmd {
            self.run(c, window, cx);
            return;
        }
        match self.pane {
            Pane::List => self.list_key(k, ctrl, shift, window, cx),
            Pane::Tree => self.tree_key(k, ctrl, window, cx),
        }
        cx.notify();
    }

    fn list_key(&mut self, k: &Keystroke, ctrl: bool, shift: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (at, last) = (self.list().cursor, self.list().items.len().saturating_sub(1));
        let to = match k.key.as_str() {
            "up" => at.saturating_sub(1),
            "down" if self.list().selected.is_empty() && at == 0 => 0,
            "down" => at + 1,
            "pageup" => at.saturating_sub(20),
            "pagedown" => at + 20,
            "home" => 0,
            "end" => last,
            key => {
                let cmd = match (ctrl, key) {
                    (false, "enter") => Cmd::PlaySelected,
                    (true, "enter") => Cmd::Properties,
                    (false, "delete" | "backspace") => Cmd::Remove,
                    (true, "delete" | "backspace") => Cmd::Crop,
                    (true, "a") => Cmd::SelectAll,
                    _ => return,
                };
                return self.run(cmd, window, cx);
            }
        };
        self.list_mut().select(to.min(last), shift, false);
        self.scroll_to_cursor();
    }

    fn tree_key(&mut self, k: &Keystroke, ctrl: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (at, last) = (self.tree_cursor, self.rows.len().saturating_sub(1));
        let open = self.rows.get(at).is_some_and(|r| r.open);
        let to = match k.key.as_str() {
            "up" => at.saturating_sub(1),
            "down" => at + 1,
            "pageup" => at.saturating_sub(20),
            "pagedown" => at + 20,
            "home" => 0,
            "end" => last,
            "right" if !open => return self.toggle_row(at, cx),
            "left" if open => return self.toggle_row(at, cx),
            "left" => {
                let depth = self.rows.get(at).map_or(0, |r| r.depth);
                (0..at).rev().find(|i| self.rows[*i].depth < depth).unwrap_or(at)
            }
            "enter" => return self.run(if ctrl { Cmd::AddTree } else { Cmd::SendTree }, window, cx),
            _ => return,
        };
        if !self.rows.is_empty() {
            self.tree_cursor = to.min(last);
            self.tree_selected = BTreeSet::from([self.tree_cursor]);
            self.tree_scroll.scroll_to_item(self.tree_cursor, ScrollStrategy::Nearest);
        }
    }

    // ---- sliders and splitters -----------------------------------------------------------

    pub fn drag_to(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        match drag {
            Drag::Sidebar => self.settings.sidebar = f32::from(p.x).clamp(170.0, 520.0),
            Drag::SidebarRight => self.settings.sidebar_right = (self.width - f32::from(p.x)).clamp(170.0, 520.0),
            Drag::Column { ix, from, width, sign } => {
                let w = width + f32::from(p.x - from) * sign / self.column_scale;
                if let Some(c) = self.settings.columns.get_mut(ix) {
                    c.width = w.clamp(36.0, 700.0);
                }
            }
            Drag::Slider(area) => {
                let Some(b) = self.areas.borrow().get(&area).copied() else { return };
                let x = ((p.x - b.left()) / b.size.width).clamp(0.0, 1.0);
                let y = 1.0 - ((p.y - b.top()) / b.size.height).clamp(0.0, 1.0);
                // Settle on zero when close to it.
                let snap = |v: f32| if v.abs() < 0.6 { 0.0 } else { v };
                match area {
                    Area::Seek => {
                        self.seek_preview = self.playing.as_ref().map(|t| t.track.duration * x as f64);
                    }
                    Area::Volume => {
                        self.muted = false;
                        self.settings.volume_db = volume_from_slider(x);
                        self.apply_volume();
                    }
                    Area::Preamp => self.settings.preamp_db = snap(x * 24.0 - 12.0),
                    Area::Eq(i) => {
                        self.settings.eq[i] = snap(y * 24.0 - 12.0);
                        self.apply_eq();
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
    }

    pub fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            if let Some(to) = self.seek_preview.take() {
                self.seek_to(to);
            }
            self.touch();
            cx.notify();
        }
    }
}

/// The slider is linear in loudness terms over its upper part and reaches silence at the left.
pub fn volume_from_slider(x: f32) -> f32 {
    if x < 0.01 { -60.0 } else { (40.0 * x.log10()).max(-60.0) }
}

pub fn slider_from_volume(db: f32) -> f32 {
    if db <= -60.0 { 0.0 } else { 10f32.powf(db / 40.0) }
}

pub fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}
