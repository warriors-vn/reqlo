//! A body too large for the text editor (megabytes, up to the most the app
//! keeps): pretty-printed and split into rows in the background, then drawn
//! a screenful of rows at a time, with a search of its own.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    notification::Notification,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::big_text::{self, Rows};
use rust_i18n::t;

const ROW_HEIGHT: f32 = 20.;
const FONT_SIZE: f32 = 13.;
/// The most places a search marks; past that it says so.
const MAX_HITS: usize = 100_000;
const PAD: f32 = 12.;

struct Shown {
    text: Arc<String>,
    rows: Arc<Rows>,
    json: bool,
}

pub struct BigView {
    shown: Option<Shown>,
    /// Counts what was asked of the background, so an answer that a newer
    /// body or search has made stale is dropped.
    asked: u64,
    /// Rows are being worked out again for a new width.
    reflowing: bool,
    /// How wide the list was last drawn.
    width: Rc<Cell<Pixels>>,
    scroll: UniformListScrollHandle,
    query: Entity<InputState>,
    hits: Vec<usize>,
    hit: usize,
    searched: u64,
    searching: bool,
    _subscription: Subscription,
}

impl BigView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t!("big.find").into_owned()));
        let subscription = cx.subscribe(&query, |this: &mut Self, _, e: &InputEvent, cx| match e {
            InputEvent::Change => this.search(cx),
            InputEvent::PressEnter { .. } => this.step(1, cx),
            _ => {}
        });
        Self {
            shown: None,
            asked: 0,
            reflowing: false,
            width: Rc::new(Cell::new(px(0.))),
            scroll: UniformListScrollHandle::new(),
            query,
            hits: Vec::new(),
            hit: 0,
            searched: 0,
            searching: false,
            _subscription: subscription,
        }
    }

    /// Shows `body`, pretty-printed first when `json` and it is.
    pub fn set(&mut self, body: Vec<u8>, json: bool, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        self.shown = None;
        self.hits.clear();
        let columns = self.columns(cx);
        let task = cx.background_spawn(async move {
            let text = String::from_utf8(body).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            let pretty = if json { big_text::pretty_json(&text) } else { None };
            let json = pretty.is_some();
            let text = pretty.unwrap_or(text);
            let rows = Rows::new(&text, columns);
            Shown { text: Arc::new(text), rows: Arc::new(rows), json }
        });
        cx.spawn(async move |this, cx| {
            let shown = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    this.shown = Some(shown);
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    this.search(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Lets go of the text.
    pub fn clear(&mut self) {
        self.asked += 1;
        self.shown = None;
        self.hits.clear();
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |s, cx| s.focus(window, cx));
    }

    /// How many characters fit across, from the width last drawn.
    fn columns(&self, cx: &App) -> usize {
        let width = f32::from(self.width.get());
        if width <= 0. {
            return 120;
        }
        let gutter = self.shown.as_ref().map_or(6, |s| digits(s.rows.line_count()) + 1);
        let char = char_width(cx);
        (((width - 2. * PAD) / char) as usize).saturating_sub(gutter).max(20)
    }

    /// Splits the text into rows again when the list's width changed.
    fn reflow(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let columns = self.columns(cx);
        if self.reflowing || columns == shown.rows.columns {
            return;
        }
        self.reflowing = true;
        let scrolled = -f32::from(self.scroll.0.borrow().base_handle.offset().y);
        let top = shown.rows.start(((scrolled / ROW_HEIGHT) as usize).min(shown.rows.len().saturating_sub(1)));
        let text = shown.text.clone();
        let asked = self.asked;
        let task = cx.background_spawn(async move { Rows::new(&text, columns) });
        cx.spawn(async move |this, cx| {
            let rows = task.await;
            let _ = this.update(cx, |this, cx| {
                this.reflowing = false;
                if this.asked != asked {
                    return;
                }
                if let Some(shown) = &mut this.shown {
                    this.scroll.scroll_to_item(rows.row_of(top), ScrollStrategy::Top);
                    shown.rows = Arc::new(rows);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.searched += 1;
        let searched = self.searched;
        self.hits.clear();
        self.hit = 0;
        let needle = self.query.read(cx).value().to_string();
        let Some(shown) = self.shown.as_ref().filter(|_| !needle.is_empty()) else {
            self.searching = false;
            cx.notify();
            return;
        };
        self.searching = true;
        let text = shown.text.clone();
        let task = cx.background_spawn(async move { big_text::find(&text, &needle, MAX_HITS) });
        cx.spawn(async move |this, cx| {
            let hits = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.searched == searched {
                    this.searching = false;
                    this.hits = hits;
                    this.show_hit();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Moves to the next (`by` 1) or previous (-1) place found.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let n = self.hits.len() as isize;
        self.hit = (self.hit as isize + by).rem_euclid(n) as usize;
        self.show_hit();
        cx.notify();
    }

    fn show_hit(&self) {
        if let (Some(shown), Some(&at)) = (&self.shown, self.hits.get(self.hit)) {
            self.scroll.scroll_to_item(shown.rows.row_of(at), ScrollStrategy::Center);
        }
    }

    /// Copies the whole line row `i` is part of.
    fn copy_line(&self, i: usize, window: &mut Window, cx: &mut App) {
        let Some(shown) = &self.shown else { return };
        let rows = &shown.rows;
        let first = (0..=i).rev().find(|&r| rows.line(r).is_some()).unwrap_or(0);
        let last = (i + 1..rows.len()).find(|&r| rows.line(r).is_some()).unwrap_or(rows.len());
        let line: String = (first..last).map(|r| rows.row(&shown.text, r)).collect();
        cx.write_to_clipboard(ClipboardItem::new_string(line));
        window.push_notification(Notification::success(t!("big.copied").into_owned()), cx);
    }

    fn render_row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(shown) = &self.shown else { return div().into_any_element() };
        let theme = cx.theme();
        let text = shown.rows.row(&shown.text, i);
        let start = shown.rows.start(i);
        let gutter = digits(shown.rows.line_count());
        let number = shown.rows.line(i).map(|l| format!("{:>gutter$}", l + 1)).unwrap_or_default();
        let colors = if shown.json && shown.rows.line(i).is_some() { json_colors(text, cx) } else { Vec::new() };
        let mark = theme.warning.opacity(0.3);
        let current = theme.warning.opacity(0.7);
        let needle = self.query.read(cx).value().len();
        let from = self.hits.partition_point(|&h| h + needle <= start);
        let marks: Vec<_> = self.hits[from..]
            .iter()
            .enumerate()
            .take_while(|(_, h)| **h < start + text.len())
            .map(|(n, &h)| {
                let range = h.saturating_sub(start)..(h + needle - start).min(text.len());
                let background = if from + n == self.hit { current } else { mark };
                (range, HighlightStyle { background_color: Some(background), ..Default::default() })
            })
            .collect();
        let styled = StyledText::new(text.to_owned()).with_highlights(combine_highlights(colors, marks));
        h_flex()
            .id(("big-row", i))
            .h(px(ROW_HEIGHT))
            .px(px(PAD))
            .whitespace_nowrap()
            .hover(|s| s.bg(theme.muted.opacity(0.5)))
            .child(
                div()
                    .flex_none()
                    .w(px(char_width(cx) * (gutter + 1) as f32))
                    .text_color(theme.muted_foreground.opacity(0.7))
                    .child(number),
            )
            .child(div().flex_1().min_w_0().overflow_hidden().child(styled))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if e.click_count() >= 2 {
                    this.copy_line(i, window, cx);
                }
            }))
            .into_any_element()
    }
}

/// How many digits `n` takes.
fn digits(n: usize) -> usize {
    n.max(1).ilog10() as usize + 1
}

fn mono(cx: &App) -> Font {
    font(cx.theme().mono_font_family.clone())
}

fn char_width(cx: &App) -> f32 {
    let system = cx.text_system();
    let id = system.resolve_font(&mono(cx));
    system.advance(id, px(FONT_SIZE), 'm').map_or(8., |s| f32::from(s.width))
}

/// Colours for a row of pretty-printed JSON: keys, strings, and the rest
/// of its values.
fn json_colors(row: &str, cx: &App) -> Vec<(Range<usize>, HighlightStyle)> {
    let theme = cx.theme();
    let style = |color: Hsla| HighlightStyle { color: Some(color), ..Default::default() };
    let b = row.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let from = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                let key = b[i..].starts_with(b":");
                out.push((from..i, style(if key { theme.blue } else { theme.green })));
            }
            c if c == b'-' || c.is_ascii_digit() || c.is_ascii_alphabetic() => {
                let from = i;
                while i < b.len() && !matches!(b[i], b',' | b' ' | b']' | b'}') {
                    i += 1;
                }
                out.push((from..i, style(theme.magenta)));
            }
            _ => i += 1,
        }
    }
    out
}

impl Render for BigView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.reflow(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let Some(shown) = &self.shown else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .child(Spinner::new())
                .child(div().text_sm().text_color(muted).child(t!("big.preparing").into_owned()))
                .into_any_element();
        };
        let count = shown.rows.len();
        let note = if self.searching {
            t!("big.searching").into_owned()
        } else if self.query.read(cx).value().is_empty() {
            t!("big.lines", n = shown.rows.line_count()).into_owned()
        } else if self.hits.is_empty() {
            t!("big.none").into_owned()
        } else if self.hits.len() >= MAX_HITS {
            t!("big.hit_many", at = self.hit + 1, n = MAX_HITS).into_owned()
        } else {
            t!("big.hit", at = self.hit + 1, n = self.hits.len()).into_owned()
        };
        let none = self.hits.is_empty();
        let bar = h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div().w(px(260.)).child(
                    Input::new(&self.query)
                        .xsmall()
                        .prefix(Icon::new(IconName::Search).xsmall().text_color(muted))
                        .cleanable(true),
                ),
            )
            .child(
                Button::new("big-prev")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronUp)
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
            )
            .child(
                Button::new("big-next")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronDown)
                    .disabled(none)
                    .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
            )
            .child(div().flex_1().text_xs().text_color(muted).child(note))
            .child(div().text_xs().text_color(muted).child(t!("big.copy_hint").into_owned()));
        let width = self.width.clone();
        let list = uniform_list(
            "big-rows",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| range.map(|i| this.render_row(i, cx)).collect()),
        )
        .track_scroll(&self.scroll)
        .size_full();
        v_flex()
            .size_full()
            .child(bar)
            .child(
                div().relative().flex_1().min_h_0().font(mono(cx)).text_size(px(FONT_SIZE)).child(list).child(
                    canvas(
                        move |bounds, window, _| {
                            if width.get() != bounds.size.width {
                                width.set(bounds.size.width);
                                window.refresh();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                ),
            )
            .into_any_element()
    }
}
