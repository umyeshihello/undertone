//! Modal dialogs: properties, preferences, naming, paths and help.

use crate::app::*;
use crate::audio::{Command, output_devices};
use crate::dsp::EQ_BANDS;
use crate::state::{Column, Settings};
use crate::track::{EDITABLE, GainMode, Track, fmt_size, fmt_time};
use crate::widgets::{Icon, InputEvent, TextInput, icon};
use gpui::{prelude::*, *};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Sound,
    Display,
    Library,
}

pub struct ColumnInputs {
    title: Entity<TextInput>,
    pattern: Entity<TextInput>,
    width: f32,
    right: bool,
}

pub enum Dialog {
    Path { input: Entity<TextInput>, library: bool },
    Name { input: Entity<TextInput>, list: u64 },
    Properties { tracks: Vec<Arc<Track>>, fields: Vec<(&'static str, String, Entity<TextInput>)> },
    Preferences { tab: Tab, devices: Vec<String>, group: Entity<TextInput>, now: Entity<TextInput>, columns: Vec<ColumnInputs> },
    About,
}

impl Player {
    fn input(&self, text: &str, hint: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        let theme = self.theme();
        let input = cx.new(|cx| TextInput::new(text, hint, theme, cx));
        cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Submit => this.accept_dialog(window, cx),
            InputEvent::Cancel => this.close_dialog(window, cx),
            InputEvent::Changed => cx.notify(),
        })
        .detach();
        input
    }

    fn open_dialog(&mut self, d: Dialog, first: Option<Entity<TextInput>>, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = Some(d);
        match first {
            Some(i) => {
                let f = i.read(cx).focus.clone();
                window.focus(&f, cx);
                i.update(cx, |i, cx| i.select_all(cx));
            }
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    pub fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn ask_path(&mut self, library: bool, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input("", if library { "/home/you/Music" } else { "A file, folder or .m3u8" }, window, cx);
        self.open_dialog(Dialog::Path { input: input.clone(), library }, Some(input), window, cx);
    }

    pub fn ask_name(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((list, name)) = self.lists.get(ix).map(|l| (l.id, l.name.clone())) else { return };
        let input = self.input(&name, "Playlist name", window, cx);
        self.open_dialog(Dialog::Name { input: input.clone(), list }, Some(input), window, cx);
    }

    pub fn show_properties(&mut self, tracks: Vec<Arc<Track>>, window: &mut Window, cx: &mut Context<Self>) {
        if tracks.is_empty() {
            return;
        }
        let fields: Vec<_> = EDITABLE
            .iter()
            .map(|name| {
                let value = tracks[0].tag(name).unwrap_or_default();
                let same = tracks.iter().all(|t| t.tag(name).unwrap_or_default() == value);
                let (value, hint) = if same { (value, "") } else { (String::new(), "Several values — leave empty to keep them") };
                (*name, value.clone(), self.input(&value, hint, window, cx))
            })
            .collect();
        let first = fields[0].2.clone();
        self.open_dialog(Dialog::Properties { tracks, fields }, Some(first), window, cx);
    }

    fn column_inputs(&self, columns: &[Column], window: &mut Window, cx: &mut Context<Self>) -> Vec<ColumnInputs> {
        columns
            .iter()
            .map(|c| ColumnInputs {
                title: self.input(&c.title, "Name", window, cx),
                pattern: self.input(&c.pattern, "%field%", window, cx),
                width: c.width,
                right: c.right,
            })
            .collect()
    }

    pub fn show_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let columns = self.settings.columns.clone();
        let d = Dialog::Preferences {
            tab: Tab::Sound,
            devices: output_devices(),
            group: self.input(&self.settings.group.clone(), "Leave empty for no groups", window, cx),
            now: self.input(&self.settings.now_playing.clone(), "%title%", window, cx),
            columns: self.column_inputs(&columns, window, cx),
        };
        self.open_dialog(d, None, window, cx);
    }

    pub fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(Dialog::About, None, window, cx);
    }

    pub fn accept_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.take() else { return };
        match dialog {
            Dialog::Path { input, library } => {
                let text = input.read(cx).text().trim().to_owned();
                if !text.is_empty() {
                    let path = match text.strip_prefix("~/") {
                        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
                        None => PathBuf::from(text),
                    };
                    if library {
                        self.add_library_folder(path, cx);
                    } else {
                        self.add_paths(vec![path], None, cx);
                    }
                }
            }
            Dialog::Name { input, list } => {
                let name = input.read(cx).text().trim().to_owned();
                if let Some(l) = self.lists.iter_mut().find(|l| l.id == list)
                    && !name.is_empty()
                {
                    l.name = name;
                    self.touch();
                }
            }
            Dialog::Properties { tracks, fields } => {
                let changes = fields
                    .iter()
                    .filter_map(|(name, old, input)| {
                        let new = input.read(cx).text().trim().to_owned();
                        (new != *old).then(|| ((*name).to_owned(), new))
                    })
                    .collect();
                let mut files: Vec<PathBuf> = tracks.iter().map(|t| t.path.clone()).collect();
                files.sort();
                files.dedup();
                self.write_tags(files, changes, cx);
            }
            Dialog::Preferences { group, now, columns, .. } => {
                self.settings.group = group.read(cx).text().to_owned();
                self.settings.now_playing = now.read(cx).text().to_owned();
                self.settings.columns = columns
                    .iter()
                    .map(|c| Column {
                        title: c.title.read(cx).text().to_owned(),
                        pattern: c.pattern.read(cx).text().to_owned(),
                        width: c.width,
                        right: c.right,
                    })
                    .filter(|c| !c.pattern.trim().is_empty())
                    .collect();
                if self.settings.columns.is_empty() {
                    self.settings.columns = Settings::default().columns;
                }
                self.sort = None;
                self.changed();
            }
            Dialog::About => {}
        }
        self.close_dialog(window, cx);
    }

    pub fn render_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme();
        let dialog = self.dialog.as_ref()?;
        let label = |s: &str| div().w(px(120.)).flex_none().text_color(t.dim).child(s.to_owned());
        let line = || div().flex().items_center().gap_2();
        let (title, width, accept, body): (&str, f32, &'static str, AnyElement) = match dialog {
            Dialog::Path { input, library } => (
                if *library { "Add a music folder" } else { "Add to this playlist" },
                480.,
                "Add",
                input.clone().into_any_element(),
            ),
            Dialog::Name { input, .. } => ("Rename playlist", 360., "Rename", input.clone().into_any_element()),
            Dialog::Properties { tracks, fields } => {
                let k = &tracks[0];
                let (d, s) = tracks.iter().fold((0.0, 0), |(d, s), k| (d + k.duration, s + k.size));
                let info = if tracks.len() == 1 {
                    let hz = if k.sample_rate > 0 { format!(" · {} Hz", k.sample_rate) } else { String::new() };
                    format!("{}\n{} · {} kbps{hz} · {} · {}", k.path.display(), k.codec, k.bitrate, fmt_time(d), fmt_size(s))
                } else {
                    format!("{} · {} · {}", count(tracks.len(), "track"), fmt_time(d), fmt_size(s))
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .children(fields.iter().map(|(name, _, input)| {
                        let nice = match *name {
                            "TRACKNUMBER" => "Track number".into(),
                            "TOTALTRACKS" => "Total tracks".into(),
                            "DISCNUMBER" => "Disc number".into(),
                            "TOTALDISCS" => "Total discs".into(),
                            n => format!("{}{}", &n[..1], n[1..].to_lowercase()),
                        };
                        line().child(label(&nice)).child(input.clone())
                    }))
                    .child(div().pt_2().text_size(px(12.)).text_color(t.dim).child(info));
                ("Properties", 560., "Save to files", body.into_any_element())
            }
            Dialog::Preferences { tab, devices, group, now, columns } => {
                let tabs = div().flex().gap_1().pb_3().children(
                    [(Tab::Sound, "Sound"), (Tab::Display, "Display"), (Tab::Library, "Library")].map(|(which, name)| {
                        self.text_button(name, name, *tab == which, cx, move |this, _, cx| {
                            if let Some(Dialog::Preferences { tab, .. }) = &mut this.dialog {
                                *tab = which;
                                cx.notify();
                            }
                        })
                    }),
                );
                let page = match tab {
                    Tab::Sound => self.sound_page(devices, cx).into_any_element(),
                    Tab::Library => self.library_page(cx).into_any_element(),
                    Tab::Display => div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(line().child(label("Group rows by")).child(group.clone()))
                        .child(line().child(label("Now playing")).child(now.clone()))
                        .child(div().pt_2().text_color(t.dim).child("Columns"))
                        .children(columns.iter().enumerate().map(|(i, c)| {
                            line()
                                .child(div().w(px(120.)).flex_none().child(c.title.clone()))
                                .child(div().flex_1().min_w_0().child(c.pattern.clone()))
                                .child(self.text_button(("side", i), if c.right { "Right" } else { "Left" }, false, cx, move |this, _, cx| {
                                    if let Some(Dialog::Preferences { columns, .. }) = &mut this.dialog {
                                        columns[i].right ^= true;
                                        cx.notify();
                                    }
                                }))
                                .child(self.text_button(("drop", i), "Remove", false, cx, move |this, _, cx| {
                                    if let Some(Dialog::Preferences { columns, .. }) = &mut this.dialog {
                                        columns.remove(i);
                                        cx.notify();
                                    }
                                }))
                        }))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(self.text_button("add-col", "Add column", false, cx, |this, window, cx| {
                                    let new = Column { title: "New".into(), pattern: "[%genre%]".into(), width: 120.0, right: false };
                                    let mut new = this.column_inputs(&[new], window, cx);
                                    if let Some(Dialog::Preferences { columns, .. }) = &mut this.dialog {
                                        columns.append(&mut new);
                                        cx.notify();
                                    }
                                }))
                                .child(self.text_button("reset-col", "Restore defaults", false, cx, |this, window, cx| {
                                    let mut new = this.column_inputs(&Settings::default().columns, window, cx);
                                    if let Some(Dialog::Preferences { columns, .. }) = &mut this.dialog {
                                        std::mem::swap(columns, &mut new);
                                        cx.notify();
                                    }
                                })),
                        )
                        .into_any_element(),
                };
                let body = div().flex().flex_col().child(tabs).child(div().min_h(px(330.)).child(page));
                ("Preferences", 680., "Done", body.into_any_element())
            }
            Dialog::About => {
                let keys = [
                    ("Space", "Play or pause"),
                    ("Z  X  B", "Previous, stop, next"),
                    ("Ctrl+← →", "Seek 5 seconds"),
                    ("Ctrl+↑ ↓, M", "Volume, mute"),
                    ("Enter", "Play the cursor track"),
                    ("Q, Shift+Q", "Queue, unqueue"),
                    ("S", "Stop after current"),
                    ("G", "Show the playing track"),
                    ("Ctrl+F", "Search the library"),
                    ("Ctrl+Enter", "Properties"),
                    ("Ctrl+Z, Ctrl+Y", "Undo, redo"),
                ];
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().pb_2().child(format!(
                        "Undertone {} is an independent music player written in Rust with GPUI.",
                        env!("CARGO_PKG_VERSION")
                    )))
                    .children(keys.map(|(k, what)| line().child(label(k)).child(what)));
                ("About Undertone", 440., "Close", body.into_any_element())
            }
        };
        let cancel = !matches!(dialog, Dialog::About | Dialog::Preferences { .. });
        let height = window.viewport_size().height - px(40.);
        Some(
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(black().opacity(0.45))
                    .child(
                        div()
                            .w(px(width))
                            .max_h(height)
                            .flex()
                            .flex_col()
                            .bg(t.panel)
                            .border_1()
                            .border_color(t.line)
                            .rounded(px(8.))
                            .shadow_lg()
                            .child(div().px_4().pt_3().pb_2().text_size(px(16.)).child(title.to_owned()))
                            .child(div().id("body").flex_1().min_h_0().overflow_y_scroll().px_4().py_1().child(body))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_2()
                                    .p_3()
                                    .when(cancel, |d| {
                                        d.child(self.text_button("cancel", "Cancel", false, cx, |this, window, cx| this.close_dialog(window, cx)))
                                    })
                                    .child(self.text_button("accept", accept, true, cx, |this, window, cx| this.accept_dialog(window, cx))),
                            ),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn sound_page(&self, devices: &[String], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        let s = &self.settings;
        let label = |s: &str| div().w(px(120.)).flex_none().text_color(t.dim).child(s.to_owned());
        let device = |id: usize, name: Option<String>, cx: &mut Context<Self>| {
            let on = s.device == name;
            let text = name.clone().unwrap_or_else(|| "System default".into());
            div()
                .id(("device", id))
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(3.))
                .cursor_pointer()
                .hover(|s| s.bg(t.raised))
                .child(div().w(px(12.)).when(on, |d| d.child(icon(Icon::Check, t.accent, 12.))))
                .child(div().truncate().child(text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.device = name.clone();
                    this.engine.send(Command::Device(name.clone()));
                    this.touch();
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().flex().child(label("Output")).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .id("devices")
                                .max_h(px(96.))
                                .overflow_y_scroll()
                                .child(device(0, None, cx))
                                .children(devices.iter().enumerate().map(|(i, d)| device(i + 1, Some(d.clone()), cx))),
                        )
                        .child(div().px_2().text_size(px(12.)).text_color(t.dim).child(format!("Using: {}", self.output))),
                ),
            )
            .child(div().flex().items_center().child(label("ReplayGain")).child(div().flex().gap_1().children(
                [(GainMode::Off, "Off"), (GainMode::Track, "Track"), (GainMode::Album, "Album")].map(|(m, name)| {
                    self.text_button(name, name, s.gain_mode == m, cx, move |this, window, cx| this.run(Cmd::Gain(m), window, cx))
                }),
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(label("Preamp"))
                    .child(self.slider(Area::Preamp, (s.preamp_db + 12.0) / 24.0, px(240.).into(), cx))
                    .child(format!("{:+.1} dB", s.preamp_db))
                    .child(div().text_size(px(12.)).text_color(t.dim).child("From the next track on")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(label("Equaliser"))
                    .child(div().flex().gap_1()
                        .child(self.text_button("eq-on", if s.eq_on { "On" } else { "Off" }, s.eq_on, cx, |this, _, cx| {
                            this.settings.eq_on ^= true;
                            this.apply_eq();
                            this.touch();
                            cx.notify();
                        }))
                        .child(self.text_button("eq-flat", "Flatten", false, cx, |this, _, cx| {
                            this.settings.eq = [0.0; 10];
                            this.apply_eq();
                            this.touch();
                            cx.notify();
                        }))),
            )
            .child(div().flex().justify_between().when(!s.eq_on, |d| d.opacity(0.5)).children((0..10).map(|i| {
                let db = s.eq[i];
                let y = (db + 12.0) / 24.0;
                let areas = self.areas.clone();
                let hz = EQ_BANDS[i];
                div()
                    .w(px(54.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .text_size(px(11.))
                    .child(format!("{db:+.1}"))
                    .child(
                        canvas(
                            move |b, _, _| { areas.borrow_mut().insert(Area::Eq(i), b); },
                            move |b, _, window, _| {
                                let mid = b.center().x;
                                let at = |v: f32| b.bottom() - b.size.height * v;
                                window.paint_quad(fill(Bounds::from_corners(point(mid - px(2.), b.top()), point(mid + px(2.), b.bottom())), t.line));
                                let (lo, hi) = (y.min(0.5), y.max(0.5));
                                window.paint_quad(fill(Bounds::from_corners(point(mid - px(2.), at(hi)), point(mid + px(2.), at(lo))), t.accent));
                                let knob = Bounds::centered_at(point(mid, at(y)), size(px(20.), px(8.)));
                                window.paint_quad(fill(knob, t.text).corner_radii(px(3.)));
                            },
                        )
                        .w(px(30.))
                        .h(px(110.)),
                    )
                    .child(div().text_color(t.dim).child(if hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { format!("{hz}") }))
                    .id(("eq", i))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        let area = Area::Eq(i);
                        // Clicks on the captions around the slider should not move it.
                        if this.areas.borrow().get(&area).is_some_and(|b| b.contains(&e.position)) {
                            this.drag = Some(Drag::Slider(area));
                            this.drag_to(e.position, cx);
                        }
                    }))
            })))
    }

    fn library_page(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_color(t.dim).child(format!("{} in the library", count(self.library.tracks.len(), "track"))))
            .children(self.library.folders.iter().enumerate().map(|(i, f)| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().child(f.display().to_string()))
                    .child(self.text_button(("folder", i), "Remove", false, cx, move |this, _, cx| {
                        this.library.folders.remove(i);
                        this.rescan(cx);
                    }))
            }))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pt_2()
                    .child(self.text_button("lib-add", "Add folder", false, cx, |this, window, cx| {
                        this.close_dialog(window, cx);
                        this.run(Cmd::LibraryFolder, window, cx)
                    }))
                    .child(self.text_button("lib-scan", "Rescan", false, cx, |this, window, cx| this.run(Cmd::Rescan, window, cx))),
            )
            .child(div().pt_2().text_size(px(12.)).text_color(t.dim).child("Removing a folder only forgets it. Your files are never deleted."))
    }
}
