//! The main window.

use crate::app::*;
use crate::app::Menu;
use crate::library::VIEWS;
use crate::playlist::Order;
use crate::state::{COLUMNS, LAYOUTS, Layout};
use crate::theme::PALETTES;
use crate::titlefmt::{Env, Format};
use crate::track::{GainMode, Track, fmt_size, fmt_time};
use crate::widgets::{Icon, icon};
use gpui::{prelude::*, *};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

pub const MENUS: [&str; 6] = ["File", "Edit", "View", "Playback", "Library", "Help"];

/// Columns are never squeezed below this, so numbers and lengths stay whole.
const KEEP: f32 = 72.0;

/// Payloads for drag and drop.
struct DragRows(usize);
struct DragTree(Vec<Arc<Track>>);

struct DragLabel(SharedString, crate::theme::Theme);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(4.))
            .bg(self.1.accent)
            .text_color(self.1.on_accent)
            .text_size(px(12.))
            .child(self.0.clone())
    }
}

/// Remembers where an element was painted, for sliders and for placing menus.
fn track_area(this: &Player, area: Area) -> impl IntoElement + use<> {
    let areas = this.areas.clone();
    canvas(move |b, _, _| { areas.borrow_mut().insert(area, b); }, |_, _, _, _| {}).absolute().size_full()
}

impl Player {
    pub fn slider(&self, area: Area, value: f32, width: Length, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let value = value.clamp(0.0, 1.0);
        div()
            .id(ElementId::Name(format!("{area:?}").into()))
            .relative()
            .w(width)
            .h(px(18.))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(track_area(self, area))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(t.line)
                    .child(div().h_full().rounded_full().w(relative(value)).bg(t.accent))
                    .child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .left(relative(value))
                            .ml(px(-6.))
                            .size(px(12.))
                            .rounded_full()
                            .bg(t.text),
                    ),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.drag = Some(Drag::Slider(area));
                this.drag_to(e.position, cx);
                cx.stop_propagation();
            }))
    }

    pub fn row_height(&self) -> f32 {
        if self.settings.roomy { 25.0 } else { 20.0 }
    }

    fn icon_button(&self, id: &'static str, kind: Icon, on: bool, cmd: Cmd, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        div()
            .id(id)
            .size(px(if self.settings.layout.deck { 30. } else { 24. }))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .cursor_pointer()
            .when(on, |d| d.bg(t.accent))
            .hover(|s| if on { s } else { s.bg(t.raised) })
            .child(icon(kind, if on { t.on_accent } else { t.text }, if self.settings.layout.deck { 15. } else { 13. }))
            .on_click(cx.listener(move |this, _, window, cx| this.run(cmd.clone(), window, cx)))
    }

    fn menu_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let current = self.menu.as_ref().and_then(|m| m.bar);
        div().h(px(28.)).flex_none().flex().items_center().px_1().bg(t.panel).children(
            MENUS.iter().enumerate().map(|(i, name)| {
                div()
                    .id(*name)
                    .relative()
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(current == Some(i), |d| d.bg(t.select))
                    .hover(|s| s.bg(t.raised))
                    .child(track_area(self, Area::Menu(i)))
                    .child(*name)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        if this.menu.as_ref().is_some_and(|m| m.bar == Some(i)) {
                            this.menu = None;
                        } else {
                            this.open_bar_menu(i);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.menu.as_ref().is_some_and(|m| m.bar.is_some_and(|b| b != i)) {
                            this.open_bar_menu(i);
                            cx.notify();
                        }
                    }))
            }),
        )
    }

    fn below(&self, area: Area) -> Point<Pixels> {
        self.areas.borrow().get(&area).map_or(point(px(0.), px(0.)), |b| point(b.left(), b.bottom() + px(4.)))
    }

    fn open_bar_menu(&mut self, i: usize) {
        use MenuRow::*;
        let item = |label: &str, keys, cmd| Item { label: label.into(), keys, cmd, on: false, enabled: true };
        let check = |label: &str, keys, cmd, on| Item { label: label.into(), keys, cmd, on, enabled: true };
        let when = |label: &str, keys, cmd, enabled| Item { label: label.into(), keys, cmd, on: false, enabled };
        let has = !self.list().selected.is_empty();
        let any = !self.list().items.is_empty();
        let playing = self.playing.is_some();
        let rows = match i {
            0 => vec![
                item("Add files…", "Ctrl+O", Cmd::AddFiles),
                item("Add folder…", "", Cmd::AddFolder),
                item("Add by path…", "Ctrl+L", Cmd::AddPath),
                Line,
                item("New playlist", "Ctrl+N", Cmd::NewList),
                item("Open playlist file…", "", Cmd::LoadList),
                when("Save playlist as M3U…", "Ctrl+S", Cmd::SaveList, any),
                Line,
                item("Preferences…", "Ctrl+P", Cmd::Preferences),
                item("Quit", "Ctrl+Q", Cmd::Quit),
            ],
            1 => vec![
                item("Undo", "Ctrl+Z", Cmd::Undo),
                item("Redo", "Ctrl+Y", Cmd::Redo),
                Line,
                when("Select all", "Ctrl+A", Cmd::SelectAll, any),
                when("Remove", "Del", Cmd::Remove, has),
                when("Crop to selection", "Ctrl+Del", Cmd::Crop, has),
                when("Clear playlist", "", Cmd::Clear, any),
                when("Remove duplicates", "", Cmd::Dedupe, any),
                Line,
                Heading("Sort selection, or everything"),
                when("By artist", "", Cmd::Sort("%album artist%|%year%|%album%|$num(%disc%,3)|%track%|%title%"), any),
                when("By album", "", Cmd::Sort("%album%|$num(%disc%,3)|%track%|%title%"), any),
                when("By title", "", Cmd::Sort("%title%"), any),
                when("By file path", "", Cmd::Sort("%path%"), any),
                when("Shuffle rows", "", Cmd::Shuffle, any),
                when("Reverse rows", "", Cmd::Reverse, any),
            ],
            2 => {
                let l = self.settings.layout;
                let mut rows = vec![Heading("Layout")];
                rows.extend(LAYOUTS.iter().map(|(name, p)| check(name, "", Cmd::Layout(*p), l == *p)));
                rows.extend([
                    Line,
                    Heading("Panels"),
                    check("Library", "", Cmd::Layout(Layout { tree: !l.tree, ..l }), l.tree),
                    check("Cover", "", Cmd::Layout(Layout { art: !l.art, ..l }), l.art),
                    check("Track details", "", Cmd::Layout(Layout { details: !l.details, ..l }), l.details),
                    check("Cover and details on the right", "", Cmd::Layout(Layout { right: !l.right, ..l }), l.right),
                    check("Playlist tabs", "", Cmd::Layout(Layout { tabs: !l.tabs, ..l }), l.tabs),
                    check("Status bar", "", Cmd::Layout(Layout { status: !l.status, ..l }), l.status),
                    Line,
                    Heading("Colours"),
                ]);
                rows.extend(PALETTES.iter().enumerate().map(|(i, name)| check(name, "", Cmd::Palette(i), self.settings.palette == i)));
                rows.extend([
                    Line,
                    when("Show playing track", "G", Cmd::ShowPlaying, playing),
                    check("Roomy rows", "", Cmd::Roomy, self.settings.roomy),
                ]);
                rows
            }
            3 => {
                let mut rows = vec![
                    item(if playing && !self.paused { "Pause" } else { "Play" }, "Space", Cmd::PlayPause),
                    when("Stop", "X", Cmd::Stop, playing),
                    item("Previous", "Z", Cmd::Prev),
                    item("Next", "B", Cmd::Next),
                    when("Play a random track", "", Cmd::Random, any),
                    Line,
                    Heading("Order"),
                ];
                rows.extend(Order::ALL.map(|o| check(o.label(), "", Cmd::SetOrder(o), self.settings.order == o)));
                rows.extend([
                    Line,
                    check("Stop after current", "S", Cmd::StopAfter, self.stop_after),
                    check("Playback follows cursor", "", Cmd::TogglePlaybackFollows, self.settings.playback_follows_cursor),
                    check("Cursor follows playback", "", Cmd::ToggleCursorFollows, self.settings.cursor_follows_playback),
                    Line,
                    Heading("ReplayGain"),
                    check("Off", "", Cmd::Gain(GainMode::Off), self.settings.gain_mode == GainMode::Off),
                    check("Per track", "", Cmd::Gain(GainMode::Track), self.settings.gain_mode == GainMode::Track),
                    check("Per album", "", Cmd::Gain(GainMode::Album), self.settings.gain_mode == GainMode::Album),
                ]);
                rows
            }
            4 => vec![
                item("Add music folder…", "", Cmd::LibraryFolder),
                item("Add music folder by path…", "", Cmd::LibraryPath),
                item("Rescan", "", Cmd::Rescan),
                Line,
                item("Search", "Ctrl+F", Cmd::Search),
                Line,
                Heading("Arrange tree by"),
            ]
            .into_iter()
            .chain(VIEWS.iter().enumerate().map(|(i, (name, _))| check(name, "", Cmd::View(i), self.settings.view == i)))
            .collect(),
            _ => vec![item("About and shortcuts", "", Cmd::About)],
        };
        self.menu = Some(Menu { at: self.below(Area::Menu(i)), bar: Some(i), rows });
    }

    fn list_menu(&mut self, at: Point<Pixels>) {
        let item = |label: &str, keys, cmd| MenuRow::Item { label: label.into(), keys, cmd, on: false, enabled: true };
        self.menu = Some(Menu {
            at,
            bar: None,
            rows: vec![
                item("Play", "Enter", Cmd::PlaySelected),
                item("Add to queue", "Q", Cmd::Queue),
                item("Remove from queue", "Shift+Q", Cmd::Unqueue),
                MenuRow::Line,
                item("Remove", "Del", Cmd::Remove),
                item("Crop to selection", "Ctrl+Del", Cmd::Crop),
                MenuRow::Line,
                item("Show in file manager", "", Cmd::Reveal),
                item("Properties…", "Ctrl+Enter", Cmd::Properties),
            ],
        });
    }

    fn tree_menu(&mut self, at: Point<Pixels>) {
        let item = |label: &str, keys, cmd| MenuRow::Item { label: label.into(), keys, cmd, on: false, enabled: true };
        self.menu = Some(Menu {
            at,
            bar: None,
            rows: vec![
                item("Replace current playlist", "Enter", Cmd::SendTree),
                item("Add to current playlist", "Ctrl+Enter", Cmd::AddTree),
                item("Open in new playlist", "", Cmd::NewFromTree),
                MenuRow::Line,
                item("Properties…", "", Cmd::TreeProperties),
            ],
        });
    }

    fn menu_popup(&self, menu: &Menu, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let rows: Vec<AnyElement> = menu
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| match row {
                MenuRow::Line => div().h(px(1.)).my(px(4.)).bg(t.line).into_any_element(),
                MenuRow::Heading(s) => {
                    div().px(px(26.)).pt(px(3.)).text_size(px(11.)).text_color(t.dim).child(*s).into_any_element()
                }
                MenuRow::Item { label, keys, cmd, on, enabled } => {
                    let cmd = cmd.clone();
                    div()
                        .id(i)
                        .h(px(24.))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(3.))
                        .child(div().w(px(12.)).when(*on, |d| d.child(icon(Icon::Check, t.accent, 12.))))
                        .child(div().flex_1().whitespace_nowrap().child(label.clone()))
                        .child(div().pl(px(24.)).text_size(px(11.)).text_color(t.dim).child(*keys))
                        .when(!*enabled, |d| d.text_color(t.dim).opacity(0.6))
                        .when(*enabled, |d| {
                            d.cursor_pointer().hover(|s| s.bg(t.select)).on_click(cx.listener(move |this, _, window, cx| {
                                this.run(cmd.clone(), window, cx)
                            }))
                        })
                        .into_any_element()
                }
            })
            .collect();
        deferred(
            anchored().position(menu.at).snap_to_window_with_margin(px(6.)).child(
                div()
                    .id("menu")
                    .occlude()
                    .max_h(px(self.height - 12.0))
                    .overflow_y_scroll()
                    .min_w(px(230.))
                    .p(px(4.))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(6.))
                    .shadow_lg()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }))
                    .children(rows),
            ),
        )
        .with_priority(2)
    }

    fn splitter(&self, id: &'static str, drag: Drag, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        div()
            .id(id)
            .w(px(5.))
            .h_full()
            .flex_none()
            .bg(t.panel)
            .border_x_1()
            .border_color(t.line)
            .relative()
            // The grab area is wider than the line, and painted late so it wins over its neighbours.
            .child(deferred(
                div()
                    .id("grab")
                    .absolute()
                    .top_0()
                    .left(px(-3.))
                    .w(px(9.))
                    .h_full()
                    .occlude()
                    .cursor_col_resize()
                    .hover(|s| s.bg(t.select))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, _| this.drag = Some(drag))),
            ))
    }

    /// The chosen layout, with the right column folded into the left one on narrow windows.
    fn layout(&self) -> Layout {
        let l = self.settings.layout;
        Layout { right: l.right && self.width >= 900.0, ..l }
    }

    fn column_width(&self, width: f32) -> f32 {
        let keep = width.min(KEEP);
        keep + (width - keep) * self.column_scale
    }

    /// Side columns give way first when the window is narrow.
    fn side_width(&self, wanted: f32) -> f32 {
        let columns = if self.layout().right { 0.26 } else { 0.36 };
        wanted.min(self.width * columns)
    }

    fn cover(&self, width: f32) -> impl IntoElement + use<> {
        let t = self.theme();
        div()
            .w_full()
            .h(px(width.min(300.0).min(self.height * 0.3)))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.bg)
            .text_size(px(12.))
            .text_color(t.dim)
            .map(|d| match &self.art {
                Some(art) => d.child(img(art.clone()).size_full().object_fit(ObjectFit::Contain)),
                None => d.child("No cover"),
            })
    }

    /// Fields of the playing track, or of the one under the cursor when stopped.
    fn details(&self) -> impl IntoElement + use<> {
        let t = self.theme();
        let list = self.list();
        let track = self.playing.as_ref().map(|p| &p.track).or_else(|| list.items.get(list.cursor).map(|i| &i.track));
        let sections: [(&str, &[(&str, &str)]); 2] = [
            ("Tags", &[
                ("Title", "%title%"),
                ("Artist", "[%artist%]"),
                ("Album", "[%album%]"),
                ("Album artist", "[$meta(album artist)]"),
                ("Date", "[%date%]"),
                ("Genre", "[%genre%]"),
                ("Track", "[%track number%][ / %totaltracks%]"),
                ("Disc", "[%discnumber%][ / %totaldiscs%]"),
                ("Composer", "[%composer%]"),
                ("Comment", "[%comment%]"),
            ]),
            ("File", &[
                ("Length", "[%length%]"),
                ("Codec", "%codec%"),
                ("Bitrate", "[%bitrate% kbps]"),
                ("Sample rate", "[%samplerate% Hz]"),
                ("Bits", "[%bitspersample%]"),
                ("Channels", "[%channels%]"),
                ("Track gain", "[%replaygain_track_gain%]"),
                ("Album gain", "[%replaygain_album_gain%]"),
                ("File name", "%filename_ext%"),
                ("Folder", "%directoryname%"),
            ]),
        ];
        let mut rows: Vec<AnyElement> = Vec::new();
        for (heading, fields) in track.map(|_| sections).into_iter().flatten() {
            rows.push(div().px_2().pt_1().text_color(t.accent).child(heading).into_any_element());
            for (name, pattern) in fields {
                let value = track.map(|k| Format::new(pattern).eval(k, &Env::default())).unwrap_or_default();
                if !value.is_empty() {
                    let row = div()
                        .px_2()
                        .flex()
                        .gap_2()
                        .child(div().w(px(76.)).flex_none().text_color(t.dim).child(*name))
                        .child(div().flex_1().min_w_0().truncate().child(value));
                    rows.push(row.into_any_element());
                }
            }
        }
        if rows.is_empty() {
            rows.push(div().p_2().text_color(t.dim).child("No track selected").into_any_element());
        }
        div()
            .id("details")
            .flex_1()
            .min_h(px(60.))
            .overflow_y_scroll()
            .bg(t.bg)
            .text_size(px(12.))
            .children(rows)
    }

    /// Cover and details, stacked; they sit under the tree or in the right column.
    fn info(&self, width: f32) -> Vec<AnyElement> {
        let l = self.layout();
        let mut out = Vec::new();
        if l.details {
            out.push(self.details().into_any_element());
        }
        if l.art {
            out.push(self.cover(width).into_any_element());
        }
        out
    }

    fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let l = self.layout();
        let info = if l.right { Vec::new() } else { self.info(width) };
        div()
            .w(px(width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(t.panel)
            .when(l.tree, |d| d.child(self.tree_panel(cx)))
            .when(!l.tree && !l.details, |d| d.child(div().flex_1()))
            .when(!info.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .border_t_1()
                        .border_color(t.line)
                        .map(|d| if l.details { d.flex_1() } else { d.flex_none() })
                        .children(info),
                )
            })
    }

    fn tree_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let view = VIEWS.get(self.settings.view).unwrap_or(&VIEWS[0]).0;
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().p_1().child(self.search.clone()))
            .child(
                div()
                    .id("view")
                    .relative()
                    .mx_2()
                    .mb_1()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(11.5))
                    .text_color(t.dim)
                    .cursor_pointer()
                    .hover(|s| s.text_color(t.text))
                    .child(track_area(self, Area::View))
                    .child(icon(Icon::Open, t.dim, 9.))
                    .child(view)
                    .child(div().flex_1())
                    .child(count(self.tree.tracks.len(), "track"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let rows = VIEWS
                            .iter()
                            .enumerate()
                            .map(|(i, (name, _))| MenuRow::Item {
                                label: (*name).into(),
                                keys: "",
                                cmd: Cmd::View(i),
                                on: this.settings.view == i,
                                enabled: true,
                            })
                            .collect();
                        this.menu = Some(Menu { at: this.below(Area::View), bar: None, rows });
                        cx.notify();
                    })),
            )
            .child(if self.rows.is_empty() {
                self.empty_library(cx).into_any_element()
            } else {
                uniform_list("tree", self.rows.len(), cx.processor(Self::tree_rows))
                    .track_scroll(&self.tree_scroll)
                    .flex_1()
                    .bg(t.bg)
                    .into_any_element()
            })
    }

    fn empty_library(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let empty = self.library.tracks.is_empty();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(40.))
            .px_4()
            .gap_3()
            .text_color(t.dim)
            .text_center()
            .child(if self.busy.is_some() && empty {
                "Scanning…"
            } else if empty {
                "Your library is empty."
            } else {
                "No tracks match this search."
            })
            .when(empty && self.busy.is_none(), |d| {
                d.child(self.text_button("add-folder", "Add music folder", true, cx, |this, window, cx| {
                    this.run(Cmd::LibraryFolder, window, cx)
                }))
            })
    }

    pub fn text_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        primary: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let t = self.theme();
        div()
            .id(id.into())
            .flex_none()
            .px_3()
            .h(px(26.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .whitespace_nowrap()
            .map(|d| if primary { d.bg(t.accent).text_color(t.on_accent) } else { d.bg(t.raised).text_color(t.text) })
            .hover(|s| s.opacity(0.85))
            .child(label.into())
            .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx)))
            .into_any_element()
    }

    fn tree_rows(&mut self, range: std::ops::Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let t = self.theme();
        range
            .map(|i| {
                let row = &self.rows[i];
                let selected = self.tree_selected.contains(&i);
                let tracks: Vec<_> = if selected {
                    self.tree_tracks()
                } else {
                    self.tree.tracks[row.tracks.clone()].to_vec()
                };
                let label: SharedString = count(tracks.len(), "track").into();
                let n = row.tracks.len();
                div()
                    .id(i)
                    .h(px(self.row_height() - 1.0))
                    .w_full()
                    .pl(px(8.0 + row.depth as f32 * 14.0))
                    .pr_2()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .when(selected, |d| d.bg(t.select))
                    .hover(|s| if selected { s } else { s.bg(t.raised) })
                    .child(
                        div()
                            .id("arrow")
                            .size(px(14.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!row.leaf, |d| {
                                d.child(icon(if row.open { Icon::Open } else { Icon::Closed }, t.dim, 10.))
                                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                                        this.toggle_row(i, cx);
                                        cx.stop_propagation();
                                        cx.notify();
                                    }))
                            }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(row.label.clone()))
                    .when(!row.leaf, |d| {
                        d.child(div().flex_none().text_size(px(11.)).text_color(t.dim).child(n.to_string()))
                    })
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        this.pane = Pane::Tree;
                        if e.modifiers.secondary(cx) {
                            if !this.tree_selected.remove(&i) {
                                this.tree_selected.insert(i);
                            }
                        } else if e.modifiers.shift {
                            let c = this.tree_cursor;
                            this.tree_selected = (c.min(i)..=c.max(i)).collect();
                            cx.notify();
                            return;
                        } else if !this.tree_selected.contains(&i) {
                            this.tree_selected = BTreeSet::from([i]);
                        }
                        this.tree_cursor = i;
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        if e.click_count() == 2 {
                            this.run(Cmd::SendTree, window, cx);
                            this.play_index(0);
                        }
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        this.pane = Pane::Tree;
                        if !this.tree_selected.contains(&i) {
                            this.tree_selected = BTreeSet::from([i]);
                        }
                        this.tree_cursor = i;
                        this.tree_menu(e.position);
                        cx.notify();
                    }))
                    .on_drag(DragTree(tracks), move |_, _, _, cx| cx.new(|_| DragLabel(label.clone(), t)))
            })
            .collect()
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let playing = self.playing.as_ref().map(|p| p.list);
        div()
            .id("tabs")
            .h(px(32.))
            .flex_none()
            .flex()
            .items_end()
            .px_2()
            .gap(px(2.))
            .bg(t.panel)
            .overflow_x_scroll()
            .children(self.lists.iter().enumerate().map(|(i, l)| {
                let on = i == self.active;
                div()
                    .id(i)
                    .group("tab")
                    .h(px(27.))
                    .flex_none()
                    .max_w(px(220.))
                    .pl_3()
                    .pr_1()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_t(px(5.))
                    .cursor_pointer()
                    .map(|d| if on { d.bg(t.bg) } else { d.text_color(t.dim).hover(|s| s.bg(t.raised)) })
                    .when(playing == Some(l.id), |d| d.child(icon(Icon::Play, t.accent, 9.)))
                    .child(div().truncate().child(l.name.clone()))
                    .child(
                        div()
                            .id("close")
                            .p(px(3.))
                            .rounded(px(3.))
                            .opacity(0.)
                            .group_hover("tab", |s| s.opacity(1.))
                            .hover(|s| s.bg(t.select))
                            .child(icon(Icon::Close, t.dim, 10.))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.run(Cmd::CloseList(i), window, cx)
                            })),
                    )
                    .drag_over::<DragRows>(move |s, _, _, _| s.bg(t.select))
                    .drag_over::<DragTree>(move |s, _, _, _| s.bg(t.select))
                    .on_drop(cx.listener(move |this, _: &DragRows, _, cx| {
                        this.copy_selected_to(i);
                        cx.notify();
                    }))
                    .on_drop(cx.listener(move |this, d: &DragTree, _, cx| {
                        let tracks = d.0.clone();
                        this.activate(i);
                        this.edit(|l| l.insert(l.items.len(), tracks));
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        if e.click_count() == 2 {
                            this.run(Cmd::RenameList(i), window, cx);
                        } else {
                            this.activate(i);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        let item = |label: &str, keys, cmd| MenuRow::Item { label: label.into(), keys, cmd, on: false, enabled: true };
                        this.activate(i);
                        this.menu = Some(Menu {
                            at: e.position,
                            bar: None,
                            rows: vec![
                                item("Rename…", "F2", Cmd::RenameList(i)),
                                item("Save as M3U…", "Ctrl+S", Cmd::SaveList),
                                item("Close", "Ctrl+W", Cmd::CloseList(i)),
                            ],
                        });
                        cx.notify();
                    }))
            }))
            .child(
                div()
                    .id("new-tab")
                    .size(px(26.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.raised))
                    .child(icon(Icon::Plus, t.dim, 12.))
                    .on_click(cx.listener(|this, _, window, cx| this.run(Cmd::NewList, window, cx))),
            )
    }

    fn column_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let columns = self.shown_columns();
        let flex_at = columns.iter().position(|c| c.width == 0.0).unwrap_or(usize::MAX);
        div()
            .h(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(t.line)
            .text_size(px(11.5))
            .text_color(t.dim)
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                let mut rows = vec![MenuRow::Heading("Columns")];
                rows.extend(COLUMNS.iter().map(|c| MenuRow::Item {
                    label: c.0.into(),
                    keys: "",
                    cmd: Cmd::Column(c.0),
                    on: this.settings.columns.iter().any(|x| x.title == c.0),
                    enabled: true,
                }));
                rows.push(MenuRow::Line);
                rows.push(MenuRow::Item { label: "Custom columns…".into(), keys: "", cmd: Cmd::Preferences, on: false, enabled: true });
                this.menu = Some(Menu { at: e.position, bar: None, rows });
                cx.notify();
            }))
            .child(div().w(px(30.)).flex_none())
            .children(columns.iter().enumerate().map(|(i, c)| {
                let arrow = self.sort.filter(|(s, _)| *s == i).map(|(_, down)| if down { " ↓" } else { " ↑" });
                // The grip sits on the side facing the stretching column, so it follows the mouse.
                let after = i > flex_at;
                let width = c.width;
                div()
                    .id(i)
                    .relative()
                    .h_full()
                    .px_2()
                    .flex()
                    .items_center()
                    .when(c.right, |d| d.justify_end())
                    .map(|d| if width == 0.0 { d.flex_1().min_w_0() } else { d.w(px(self.column_width(width))).flex_none() })
                    .cursor_pointer()
                    .hover(|s| s.text_color(t.text))
                    .child(div().truncate().child(format!("{}{}", c.title, arrow.unwrap_or(""))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let down = this.sort.is_some_and(|(s, d)| s == i && !d);
                        let pattern = this.settings.columns[i].pattern.clone();
                        this.edit(|l| {
                            l.select_all();
                            l.sort(&pattern, down);
                            l.selected.clear();
                        });
                        this.sort = Some((i, down));
                        cx.notify();
                    }))
                    .when(width > 0.0, |d| {
                        d.child(
                            div()
                                .id("grip")
                                .absolute()
                                .top_0()
                                .h_full()
                                .w(px(7.))
                                .map(|d| if after { d.left(px(-3.)).border_l_1() } else { d.right(px(-3.)).border_r_1() })
                                .border_color(t.line)
                                .cursor_col_resize()
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    let sign = if after { -1.0 } else { 1.0 };
                                    this.drag = Some(Drag::Column { ix: i, from: e.position.x, width, sign });
                                    cx.stop_propagation();
                                })),
                        )
                    })
            }))
    }

    fn list_rows(&mut self, range: std::ops::Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = self.theme();
        let list = self.list();
        let columns = self.shown_columns();
        let formats: Vec<Format> = columns.iter().map(|c| Format::new(&c.pattern)).collect();
        let playing = self.playing.as_ref().map(|p| p.uid);
        let focused = self.pane == Pane::List;
        range
            .map(|r| match &self.display[r] {
                DisplayRow::Group { label, first, count: n } => {
                    let (first, n) = (*first, *n);
                    div()
                        .id(("group", r))
                        .h(px(self.row_height()))
                        .w_full()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_color(t.accent)
                        .child(div().truncate().child(label.clone()))
                        .child(div().flex_1().min_w(px(20.)).h(px(1.)).bg(t.line))
                        .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            this.pane = Pane::List;
                            let l = this.list_mut();
                            l.select(first, false, e.modifiers().secondary(cx));
                            l.select(first + n - 1, true, e.modifiers().secondary(cx));
                            l.cursor = first;
                            if e.click_count() == 2 {
                                this.play_index(first);
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                }
                DisplayRow::Track(i) => {
                    let i = *i;
                    let item = &list.items[i];
                    let selected = list.selected.contains(&i);
                    let now = playing == Some(item.uid);
                    let queued = self.queue.iter().position(|q| q.1 == item.uid);
                    let label: SharedString = count(if selected { list.selected.len() } else { 1 }, "track").into();
                    div()
                        .id(("track", r))
                        .h(px(self.row_height()))
                        .w_full()
                        .flex()
                        .items_center()
                        .when(i % 2 == 1, |d| d.bg(t.stripe))
                        .when(selected, |d| d.bg(t.select))
                        .when(!selected, |d| d.hover(|s| s.bg(t.raised)))
                        .border_1()
                        .border_color(if focused && list.cursor == i { t.accent.opacity(0.45) } else { transparent_black() })
                        .child(
                            div()
                                .w(px(29.))
                                .flex_none()
                                .flex()
                                .justify_center()
                                .text_size(px(11.))
                                .text_color(t.warm)
                                .map(|d| {
                                    if now {
                                        d.child(icon(if self.paused { Icon::Pause } else { Icon::Play }, t.accent, 11.))
                                    } else if let Some(q) = queued {
                                        d.child(format!("Q{}", q + 1))
                                    } else {
                                        d
                                    }
                                }),
                        )
                        .children(columns.iter().zip(&formats).map(|(c, f)| {
                            let main = c.width == 0.0;
                            div()
                                .px_2()
                                .when(c.right, |d| d.text_right())
                                .map(|d| if main { d.flex_1().min_w_0() } else { d.w(px(self.column_width(c.width))).flex_none().text_color(t.dim) })
                                .when(now, |d| d.text_color(t.accent))
                                .truncate()
                                .child(f.eval(&item.track, &Env::default()).replace(['\n', '\t'], " "))
                        }))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            this.pane = Pane::List;
                            let (ctrl, shift) = (e.modifiers.secondary(cx), e.modifiers.shift);
                            // Leave a multiple selection alone for now: this may start a drag.
                            if ctrl || shift || !this.list().selected.contains(&i) {
                                this.list_mut().select(i, shift, ctrl);
                            }
                            cx.notify();
                        }))
                        .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                            let m = e.modifiers();
                            if e.click_count() == 2 {
                                this.play_index(i);
                            } else if !m.secondary(cx) && !m.shift {
                                this.list_mut().select(i, false, false);
                            }
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            this.pane = Pane::List;
                            if !this.list().selected.contains(&i) {
                                this.list_mut().select(i, false, false);
                            }
                            this.list_menu(e.position);
                            cx.notify();
                        }))
                        .on_drag(DragRows(i), move |_, _, _, cx| cx.new(|_| DragLabel(label.clone(), t)))
                        .drag_over::<DragRows>(move |s, _, _, _| s.border_t_2().border_color(t.accent))
                        .drag_over::<DragTree>(move |s, _, _, _| s.border_t_2().border_color(t.accent))
                        .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_t_2().border_color(t.accent))
                        .on_drop(cx.listener(move |this, d: &DragRows, _, cx| this.drop_rows(d.0, i, cx)))
                        .on_drop(cx.listener(move |this, d: &DragTree, _, cx| {
                            let tracks = d.0.clone();
                            this.edit(|l| l.insert(i, tracks));
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .on_drop(cx.listener(move |this, d: &ExternalPaths, _, cx| {
                            this.add_paths(d.paths().to_vec(), Some(i), cx);
                            cx.stop_propagation();
                        }))
                        .into_any_element()
                }
            })
            .collect()
    }

    fn drop_rows(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        // Dropping back onto the selection is a click that wobbled, not a move.
        if from != to {
            self.sort = None;
            self.edit(|l| l.move_selected(to));
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn playlist(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let empty = self.list().items.is_empty();
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .when(self.settings.layout.tabs, |d| d.child(self.tabs(cx)))
            .child(self.column_header(cx))
            .child(
                div()
                    .id("list-area")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .on_drop(cx.listener(|this, d: &DragRows, _, cx| {
                        let end = this.list().items.len();
                        this.drop_rows(d.0, end, cx);
                    }))
                    .on_drop(cx.listener(|this, d: &DragTree, _, cx| {
                        let tracks = d.0.clone();
                        this.edit(|l| l.insert(l.items.len(), tracks));
                        cx.notify();
                    }))
                    .on_drop(cx.listener(|this, d: &ExternalPaths, _, cx| {
                        this.add_paths(d.paths().to_vec(), None, cx);
                    }))
                    .child(if empty {
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .text_color(t.dim)
                            .child("Drop files here, or drag something over from the library.")
                            .child(self.text_button("add-files", "Add files", false, cx, |this, window, cx| {
                                this.run(Cmd::AddFiles, window, cx)
                            }))
                            .into_any_element()
                    } else {
                        uniform_list("playlist", self.display.len(), cx.processor(Self::list_rows))
                            .track_scroll(&self.list_scroll)
                            .flex_1()
                            .into_any_element()
                    }),
            )
    }

    fn elapsed(&self) -> (f64, f64) {
        match &self.playing {
            Some(p) => (self.seek_preview.unwrap_or_else(|| self.engine.position()), p.track.duration),
            None => (0.0, 0.0),
        }
    }

    fn seek_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (at, duration) = self.elapsed();
        let progress = if duration > 0.0 { (at / duration) as f32 } else { 0.0 };
        self.slider(Area::Seek, progress, relative(1.).into(), cx)
    }

    fn spectrum_bars(&self) -> Canvas<()> {
        let t = self.theme();
        let bars = self.spectrum.clone();
        canvas(|_, _, _| (), move |b, _, window, _| {
            let step = b.size.width / BARS as f32;
            for (i, v) in bars.iter().enumerate() {
                let h = (b.size.height * *v).max(px(1.));
                let x = b.left() + step * i as f32;
                let bar = Bounds::new(point(x, b.bottom() - h), size(step * 0.68, h));
                let c = if *v > 0.004 { t.accent.opacity(0.35 + 0.65 * v) } else { t.line };
                window.paint_quad(fill(bar, c));
            }
        })
    }

    fn volume_label(&self) -> String {
        if self.muted {
            "Muted".into()
        } else if self.settings.volume_db <= -60.0 {
            "Silent".into()
        } else {
            format!("{:.1} dB", self.settings.volume_db)
        }
    }

    fn transport(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let running = self.playing.is_some() && !self.paused;
        let deck = self.settings.layout.deck;
        div()
            .flex()
            .flex_none()
            .items_center()
            .when(deck, |d| d.gap_1())
            .child(self.icon_button("stop", Icon::Stop, false, Cmd::Stop, cx))
            .child(self.icon_button("play", if running { Icon::Pause } else { Icon::Play }, deck, Cmd::PlayPause, cx))
            .child(self.icon_button("prev", Icon::Prev, false, Cmd::Prev, cx))
            .child(self.icon_button("next", Icon::Next, false, Cmd::Next, cx))
            .child(self.icon_button("random", Icon::Dice, false, Cmd::Random, cx))
    }

    fn order_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        div()
            .id("order")
            .relative()
            .ml_2()
            .px_2()
            .h(px(26.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(t.raised))
            .child(track_area(self, Area::Order))
            .child(self.settings.order.label())
            .child(icon(Icon::Open, t.dim, 9.))
            .on_click(cx.listener(|this, _, _, cx| {
                let rows = Order::ALL
                    .iter()
                    .map(|o| MenuRow::Item {
                        label: o.label().into(),
                        keys: "",
                        cmd: Cmd::SetOrder(*o),
                        on: this.settings.order == *o,
                        enabled: true,
                    })
                    .collect();
                this.menu = Some(Menu { at: this.below(Area::Order), bar: None, rows });
                cx.notify();
            }))
    }

    /// One row holding every control, for the dense layouts.
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        div()
            .h(px(30.))
            .flex_none()
            .px_1()
            .flex()
            .items_center()
            .gap_1()
            .bg(t.panel)
            .border_b_1()
            .border_color(t.line)
            .child(self.transport(cx))
            .child(div().w(px(1.)).h(px(18.)).flex_none().bg(t.line))
            .child(self.order_button(cx))
            .child(div().w(px(1.)).h(px(18.)).flex_none().bg(t.line))
            .child(self.icon_button("mute", if self.muted { Icon::Muted } else { Icon::Speaker }, false, Cmd::Mute, cx))
            .child(div().flex_none().px_1().child(self.slider(Area::Volume, slider_from_volume(self.settings.volume_db), px(84.).into(), cx)))
            .child(div().w(px(1.)).h(px(18.)).flex_none().bg(t.line))
            .child(div().flex_1().min_w_0().px_2().child(self.seek_bar(cx)))
            .when(self.width > 900.0, |d| d.child(self.spectrum_bars().w(px(150.)).h(px(22.)).flex_none()))
    }

    /// The deck: what is playing, its spectrum, position and the transport.
    fn deck(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let (at, duration) = self.elapsed();
        let title = match &self.playing {
            Some(p) => Format::new(&self.settings.now_playing).eval(&p.track, &Env::default()),
            None => "Stopped".into(),
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .px_3()
            .py_2()
            .gap_1()
            .bg(t.panel)
            .border_t_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .when(self.playing.is_none(), |d| d.text_color(t.dim))
                            .truncate()
                            .child(title),
                    )
                    .child(self.spectrum_bars().w(px((self.width * 0.28).min(320.0))).h(px(40.)).flex_none()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_size(px(12.))
                    .child(div().w(px(52.)).text_right().child(fmt_time(at)))
                    .child(self.seek_bar(cx))
                    .child(div().w(px(52.)).text_color(t.dim).child(fmt_time(duration))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(self.transport(cx))
                    .child(self.order_button(cx))
                    .child(div().flex_1())
                    .child(self.icon_button("mute", if self.muted { Icon::Muted } else { Icon::Speaker }, false, Cmd::Mute, cx))
                    .child(self.slider(Area::Volume, slider_from_volume(self.settings.volume_db), px(120.).into(), cx))
                    .child(div().w(px(62.)).text_right().text_size(px(12.)).text_color(t.dim).child(self.volume_label())),
            )
    }

    fn status_bar(&self) -> impl IntoElement + use<> {
        let t = self.theme();
        let list = self.list();
        let left = if let Some((s, _)) = &self.status {
            s.clone()
        } else if let Some((label, n)) = &self.busy {
            format!("{label}: {}", count(n.load(Relaxed) as usize, "file"))
        } else if let Some(p) = &self.playing {
            let k = &p.track;
            let format = "%codec%[ | %bitrate% kbps][ | %samplerate% Hz][ | %bitspersample% bit][ | %channels%]";
            let (at, duration) = self.elapsed();
            let mut text = Format::new(format).eval(k, &Env::default());
            text += &format!(" | {} / {}", fmt_time(at), fmt_time(duration));
            if self.paused {
                text += " | paused";
            }
            text
        } else {
            self.output.clone()
        };
        let chosen = list.selected_tracks();
        let right = if chosen.len() > 1 {
            let (d, s) = chosen.iter().fold((0.0, 0), |(d, s), k| (d + k.duration, s + k.size));
            format!("{} selected · {} · {}", count(chosen.len(), "track"), fmt_time(d), fmt_size(s))
        } else {
            format!("{} · {}", count(list.items.len(), "track"), fmt_time(list.duration()))
        };
        div()
            .h(px(22.))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .gap_4()
            .bg(t.panel)
            .border_t_1()
            .border_color(t.line)
            .text_size(px(11.5))
            .text_color(t.dim)
            .child(div().flex_1().min_w_0().truncate().child(left))
            .when(self.stop_after, |d| d.child(div().flex_none().text_color(t.warm).child("Stops after this track")))
            .when(!self.queue.is_empty(), |d| d.child(div().flex_none().child(format!("{} queued", self.queue.len()))))
            .child(div().flex_none().child(right))
            .child(div().flex_none().w(px(54.)).text_right().child(self.volume_label()))
    }
}

impl Focusable for Player {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme();
        self.width = f32::from(window.viewport_size().width);
        self.height = f32::from(window.viewport_size().height);
        let l = self.layout();
        let left = l.tree || (!l.right && (l.art || l.details));
        let left_width = if left { self.side_width(self.settings.sidebar) } else { 0.0 };
        let right = l.right && (l.art || l.details);
        let right_width = if right { self.side_width(self.settings.sidebar_right) } else { 0.0 };
        // Squeeze fixed columns when they would leave the stretching one unreadable.
        let columns = self.shown_columns();
        let widths = columns.iter().map(|c| c.width);
        let kept: f32 = widths.clone().map(|w| w.min(KEEP)).sum();
        let extra = widths.sum::<f32>() - kept;
        let room = self.width - left_width - right_width - 40.0 - 150.0 - kept;
        self.column_scale = (room / extra.max(1.0)).clamp(0.05, 1.0);
        let menu = self.menu.as_ref().map(|m| self.menu_popup(m, cx).into_any_element());
        let dialog = self.render_dialog(window, cx);
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.drag.is_some() {
                    // The button may have been released outside the window.
                    if e.dragging() { this.drag_to(e.position, cx) } else { this.end_drag(cx) }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .text_size(px(13.))
            .line_height(px(18.))
            .child(self.menu_bar(cx))
            .when(!l.deck, |d| d.child(self.toolbar(cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(left, |d| {
                        d.child(self.sidebar(left_width, cx)).child(self.splitter("split-left", Drag::Sidebar, cx))
                    })
                    .child(self.playlist(cx))
                    .when(right, |d| {
                        d.child(self.splitter("split-right", Drag::SidebarRight, cx)).child(
                            div()
                                .w(px(right_width))
                                .flex_none()
                                .h_full()
                                .flex()
                                .flex_col()
                                .bg(t.panel)
                                .children(self.info(right_width)),
                        )
                    }),
            )
            .when(l.deck, |d| d.child(self.deck(cx)))
            .when(l.status, |d| d.child(self.status_bar()))
            .children(dialog)
            .children(menu)
    }
}
