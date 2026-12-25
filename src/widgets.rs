//! Small reusable pieces: a single-line text input and vector icons.

use crate::theme::Theme;
use gpui::{prelude::*, *};
use std::ops::Range;

pub enum InputEvent {
    Changed,
    Submit,
    Cancel,
}

pub struct TextInput {
    pub focus: FocusHandle,
    text: String,
    placeholder: SharedString,
    selection: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    line: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    scroll: Pixels,
    selecting: bool,
    pub theme: Theme,
}

impl EventEmitter<InputEvent> for TextInput {}

impl TextInput {
    pub fn new(text: &str, placeholder: &str, theme: Theme, cx: &mut Context<Self>) -> Self {
        TextInput {
            focus: cx.focus_handle().tab_stop(true),
            text: text.into(),
            placeholder: placeholder.to_owned().into(),
            selection: text.len()..text.len(),
            reversed: false,
            marked: None,
            line: None,
            bounds: None,
            scroll: px(0.),
            selecting: false,
            theme,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text = text.into();
        self.selection = text.len()..text.len();
        self.marked = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = 0..self.text.len();
        self.reversed = false;
        cx.notify();
    }

    fn head(&self) -> usize {
        if self.reversed { self.selection.start } else { self.selection.end }
    }

    fn move_to(&mut self, to: usize, extend: bool, cx: &mut Context<Self>) {
        if extend {
            let tail = if self.reversed { self.selection.end } else { self.selection.start };
            self.reversed = to < tail;
            self.selection = to.min(tail)..to.max(tail);
        } else {
            self.selection = to..to;
            self.reversed = false;
        }
        cx.notify();
    }

    fn step(&self, back: bool, word: bool) -> usize {
        let at = self.head();
        if back {
            let before = &self.text[..at];
            if word {
                let trimmed = before.trim_end();
                return trimmed.rfind(char::is_whitespace).map_or(0, |i| i + 1);
            }
            before.char_indices().next_back().map_or(0, |(i, _)| i)
        } else {
            let after = &self.text[at..];
            if word {
                let lead = after.len() - after.trim_start().len();
                return after[lead..].find(char::is_whitespace).map_or(self.text.len(), |i| at + lead + i);
            }
            after.chars().next().map_or(at, |c| at + c.len_utf8())
        }
    }

    fn insert(&mut self, range: Range<usize>, new: &str, cx: &mut Context<Self>) {
        self.text.replace_range(range.clone(), new);
        let end = range.start + new.len();
        self.selection = end..end;
        self.reversed = false;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        let ctrl = m.secondary(cx);
        let word = if cfg!(target_os = "macos") { m.alt } else { m.control };
        match k.key.as_str() {
            "left" if !self.selection.is_empty() && !m.shift => self.move_to(self.selection.start, false, cx),
            "right" if !self.selection.is_empty() && !m.shift => self.move_to(self.selection.end, false, cx),
            "left" => self.move_to(self.step(true, word), m.shift, cx),
            "right" => self.move_to(self.step(false, word), m.shift, cx),
            "home" => self.move_to(0, m.shift, cx),
            "end" => self.move_to(self.text.len(), m.shift, cx),
            "backspace" | "delete" => {
                let mut r = self.selection.clone();
                if r.is_empty() {
                    let to = self.step(k.key == "backspace", word);
                    r = r.start.min(to)..r.end.max(to);
                }
                self.insert(r, "", cx);
            }
            "enter" => cx.emit(InputEvent::Submit),
            "escape" => cx.emit(InputEvent::Cancel),
            "tab" if m.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            "a" if ctrl => self.select_all(cx),
            "c" | "x" if ctrl => {
                if !self.selection.is_empty() {
                    let s = self.text[self.selection.clone()].to_owned();
                    cx.write_to_clipboard(ClipboardItem::new_string(s));
                    if k.key == "x" {
                        self.insert(self.selection.clone(), "", cx);
                    }
                }
            }
            "v" if ctrl => {
                if let Some(s) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.insert(self.selection.clone(), &s.replace(['\n', '\r'], " "), cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn index_at(&self, p: Point<Pixels>) -> usize {
        match (&self.line, self.bounds) {
            (Some(l), Some(b)) if !self.text.is_empty() => {
                l.closest_index_for_x(p.x - b.left() + self.scroll).min(self.text.len())
            }
            _ => 0,
        }
    }

    fn to_utf16(&self, at: usize) -> usize {
        self.text[..at].encode_utf16().count()
    }

    fn from_utf16(&self, at: usize) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n >= at {
                return i;
            }
            n += c.len_utf16();
        }
        self.text.len()
    }

    fn range16(&self, r: &Range<usize>) -> Range<usize> {
        self.to_utf16(r.start)..self.to_utf16(r.end)
    }

    fn range8(&self, r: &Range<usize>) -> Range<usize> {
        self.from_utf16(r.start)..self.from_utf16(r.end)
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.range8(&r);
        *actual = Some(self.range16(&r));
        Some(self.text[r].to_owned())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range16(&self.selection), reversed: self.reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.range8(&r)).or(self.marked.take()).unwrap_or(self.selection.clone());
        self.marked = None;
        self.insert(r, new, cx);
    }

    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, sel: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| self.range8(&r)).or(self.marked.take()).unwrap_or(self.selection.clone());
        let start = r.start;
        self.insert(r, new, cx);
        self.marked = (!new.is_empty()).then(|| start..start + new.len());
        if let Some(sel) = sel {
            let base = self.to_utf16(start);
            self.selection = self.range8(&(base + sel.start..base + sel.end));
        }
    }

    fn bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let r = self.range8(&r);
        let l = self.line.as_ref()?;
        let x = |i| b.left() + l.x_for_index(i) - self.scroll;
        Some(Bounds::from_corners(point(x(r.start), b.top()), point(x(r.end), b.bottom())))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.to_utf16(self.index_at(p)))
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let focused = self.focus.is_focused(window);
        let entity = cx.entity();
        div()
            .id("input")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.selecting = true;
                if e.click_count > 1 {
                    this.select_all(cx);
                } else {
                    let at = this.index_at(e.position);
                    this.move_to(at, e.modifiers.shift, cx);
                }
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.selecting && e.dragging() {
                    let at = this.index_at(e.position);
                    this.move_to(at, true, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .cursor(CursorStyle::IBeam)
            .w_full()
            .h(px(26.))
            .px_2()
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(px(4.))
            .border_1()
            .border_color(if focused { t.accent } else { t.line })
            .bg(t.bg)
            .text_color(t.text)
            .child(
                canvas(
                    {
                        let entity = entity.clone();
                        move |bounds, window, cx| {
                            entity.update(cx, |this, _| {
                                let style = window.text_style();
                                let empty = this.text.is_empty();
                                let text: SharedString = if empty { this.placeholder.clone() } else { this.text.clone().into() };
                                let run = TextRun {
                                    len: text.len(),
                                    font: style.font(),
                                    color: if empty { t.dim } else { t.text },
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                };
                                let size = style.font_size.to_pixels(window.rem_size());
                                let line = window.text_system().shape_line(text, size, &[run], None);
                                // Keep the caret in view when the text is wider than the box.
                                let caret = if empty { px(0.) } else { line.x_for_index(this.head()) };
                                let width = bounds.size.width - px(2.);
                                this.scroll = this.scroll.min(caret).max(caret - width).max(px(0.));
                                this.line = Some(line.clone());
                                this.bounds = Some(bounds);
                                let x = |i| bounds.left() + line.x_for_index(i) - this.scroll;
                                let sel = (!this.selection.is_empty()).then(|| {
                                    Bounds::from_corners(
                                        point(x(this.selection.start), bounds.top()),
                                        point(x(this.selection.end), bounds.bottom()),
                                    )
                                });
                                let caret = Bounds::new(point(bounds.left() + caret - this.scroll, bounds.top()), gpui::size(px(1.5), bounds.size.height));
                                (line, sel, caret, this.scroll)
                            })
                        }
                    },
                    move |bounds, (line, sel, caret, scroll), window, cx| {
                        let focus = entity.read(cx).focus.clone();
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            if focused && let Some(sel) = sel {
                                window.paint_quad(fill(sel, t.select));
                            }
                            let origin = point(bounds.left() - scroll, bounds.top());
                            line.paint(origin, bounds.size.height, TextAlign::Left, None, window, cx).ok();
                            if focused {
                                window.paint_quad(fill(caret, t.accent));
                            }
                        });
                    },
                )
                .w_full()
                .h(px(18.)),
            )
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Play,
    Pause,
    Stop,
    Prev,
    Next,
    Dice,
    Speaker,
    Muted,
    Open,
    Closed,
    Close,
    Plus,
    Check,
}

/// Icons are drawn as paths on a 16-unit grid, so no font or image files are needed.
pub fn icon(kind: Icon, color: Hsla, side: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            let u = side / 16.0;
            let at = |x: f32, y: f32| point(b.left() + px(x * u), b.top() + px(y * u));
            let rect = |window: &mut Window, x, y, w, h| {
                window.paint_quad(fill(Bounds::from_corners(at(x, y), at(x + w, y + h)), color));
            };
            let shape = |window: &mut Window, pts: &[(f32, f32)]| {
                let mut p = PathBuilder::fill();
                let pts: Vec<_> = pts.iter().map(|(x, y)| at(*x, *y)).collect();
                p.add_polygon(&pts, true);
                if let Ok(p) = p.build() {
                    window.paint_path(p, color);
                }
            };
            let stroke = |window: &mut Window, pts: &[(f32, f32)]| {
                let mut p = PathBuilder::stroke(px(1.6 * u));
                p.move_to(at(pts[0].0, pts[0].1));
                pts[1..].iter().for_each(|(x, y)| p.line_to(at(*x, *y)));
                if let Ok(p) = p.build() {
                    window.paint_path(p, color);
                }
            };
            match kind {
                Icon::Play => shape(window, &[(4., 2.), (14., 8.), (4., 14.)]),
                Icon::Pause => {
                    rect(window, 3.5, 2.5, 3.2, 11.);
                    rect(window, 9.3, 2.5, 3.2, 11.);
                }
                Icon::Stop => rect(window, 3., 3., 10., 10.),
                Icon::Prev => {
                    rect(window, 2.5, 3., 2., 10.);
                    shape(window, &[(13.5, 3.), (5.5, 8.), (13.5, 13.)]);
                }
                Icon::Next => {
                    rect(window, 11.5, 3., 2., 10.);
                    shape(window, &[(2.5, 3.), (10.5, 8.), (2.5, 13.)]);
                }
                Icon::Dice => {
                    stroke(window, &[(2.5, 2.5), (13.5, 2.5), (13.5, 13.5), (2.5, 13.5), (2.5, 1.7)]);
                    for (x, y) in [(5., 5.), (9., 9.), (9., 5.), (5., 9.)] {
                        rect(window, x, y, 2., 2.);
                    }
                }
                Icon::Speaker | Icon::Muted => {
                    shape(window, &[(1.5, 5.5), (4.5, 5.5), (8.5, 2.), (8.5, 14.), (4.5, 10.5), (1.5, 10.5)]);
                    if kind == Icon::Muted {
                        stroke(window, &[(10.5, 6.), (14.5, 10.)]);
                        stroke(window, &[(14.5, 6.), (10.5, 10.)]);
                    } else {
                        stroke(window, &[(10.8, 5.5), (12., 8.), (10.8, 10.5)]);
                        stroke(window, &[(13., 3.5), (14.8, 8.), (13., 12.5)]);
                    }
                }
                Icon::Open => shape(window, &[(3., 5.), (13., 5.), (8., 11.5)]),
                Icon::Closed => shape(window, &[(5., 3.), (11.5, 8.), (5., 13.)]),
                Icon::Close => {
                    stroke(window, &[(4., 4.), (12., 12.)]);
                    stroke(window, &[(12., 4.), (4., 12.)]);
                }
                Icon::Plus => {
                    stroke(window, &[(8., 3.), (8., 13.)]);
                    stroke(window, &[(3., 8.), (13., 8.)]);
                }
                Icon::Check => stroke(window, &[(3., 8.5), (6.5, 12.), (13., 4.)]),
            }
        },
    )
    .size(px(side))
    .flex_none()
}
