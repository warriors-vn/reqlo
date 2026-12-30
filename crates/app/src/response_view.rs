//! The last response: status line, body and headers.

use crate::i18n::plural;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState, Search},
    notification::Notification,
    popover::Popover,
    spinner::Spinner,
    tab::{Tab, TabBar},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{prelude::*, *};
use rust_i18n::t;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use reqlo_core::sse::{self, SseEvent};

use crate::net::Response;
use crate::theme::{format_bytes, format_duration, status_color};

impl ResponseView {
    /// Opens the body's search panel, showing the body first if need be.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.response else { return };
        if r.error.is_some() || r.body.is_empty() {
            return;
        }
        let Some(body) = self.panes().iter().position(|p| *p == Pane::Body) else { return };
        if self.clipped {
            self.tab = body;
            self.big.update(cx, |b, cx| b.focus_search(window, cx));
            cx.notify();
        } else if self.tab != body {
            self.tab = body;
            cx.notify();
            cx.on_next_frame(window, |this, window, cx| this.open_search(window, cx));
        } else {
            self.open_search(window, cx);
        }
    }

    /// Writes the body as received, not as shown, to a file the user picks.
    fn save_to_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.response else { return };
        let disposition =
            r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-disposition")).map(|(_, v)| v.as_str());
        let name = reqlo_core::file::download_name(disposition, r.content_type());
        let body = r.body.clone();
        let dir = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let dir = [dir.join("Downloads"), dir].into_iter().find(|d| d.is_dir()).unwrap_or_default();
        let target = crate::files::save_path(&dir, &name, cx);
        cx.spawn_in(window, async move |_, cx| {
            let Some(path) = target.await else { return };
            let result = std::fs::write(&path, body);
            let _ = cx.update(|window, cx| match result {
                Ok(()) => window.push_notification(
                    Notification::success(t!("response.saved", path = path.display()).into_owned()),
                    cx,
                ),
                Err(e) => window
                    .push_notification(Notification::error(t!("response.save_failed", error = e).into_owned()), cx),
            });
        })
        .detach();
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.body.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        handle.dispatch_action(&Search, window, cx);
    }
}

/// The response so far, while its body arrives.
pub struct LiveBody {
    pub content_type: String,
    pub text: String,
    pub size: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    /// A `text/event-stream` body, as its events.
    Events,
    /// An image drawn, or a way to open a page or PDF elsewhere.
    Preview,
    /// The body as text: pretty-printed when it is JSON.
    Body,
    /// A JSON array, or the part of the body the filter picks, as a table.
    Table,
    /// JSON as it was received, when Body shows it pretty-printed.
    Raw,
    /// What a binary body is, in place of text nobody can read.
    Summary,
    Headers,
    /// A table, chart or page the post-response script made.
    Visualize,
}

/// The most events listed, and the most of a non-stream body shown while it
/// arrives.
const MAX_EVENTS: usize = 1000;
const MAX_LIVE_TEXT: usize = 100 * 1024;
/// Bodies over this are drawn by `BigView` rather than the editor:
/// highlighting and wrapping megabytes in the editor freezes the window.
const MAX_SHOWN: usize = 1024 * 1024;
/// The most rows the Table pane draws; Copy CSV takes them all.
const MAX_TABLE_ROWS: usize = 500;
const TABLE_COLUMN: f32 = 180.;
const TABLE_INDEX: f32 = 48.;

pub struct ResponseView {
    response: Option<Response>,
    sending: bool,
    live: Option<LiveBody>,
    /// The finished response's events, when it is an event stream.
    events: Option<Vec<SseEvent>>,
    preview: Option<Preview>,
    scroll: ScrollHandle,
    tab: usize,
    body: Entity<EditorState>,
    raw: Entity<EditorState>,
    /// Body shows JSON pretty-printed, so Raw is offered.
    pretty: bool,
    /// The body isn't text.
    binary: bool,
    /// The body is over `MAX_SHOWN`, so `big` draws it.
    clipped: bool,
    big: Entity<crate::big_view::BigView>,
    /// Whether "Save as mock" is offered: only for the open request's own
    /// response, not a history entry's.
    mockable: bool,
    /// The open request's recent sends, oldest first, for the trend chart.
    trend: Vec<reqlo_core::trend::Point>,
    /// A JSON body, parsed, for the filter.
    json: Option<serde_json::Value>,
    /// What the post-response script asked to have drawn.
    visual: Option<reqlo_core::visual::Visual>,
    /// An XML body as received, for the XPath filter.
    xml: Option<String>,
    /// The body as Body shows it when nothing filters it.
    shown: String,
    /// A JSONPath that cuts Body down; kept from one response to the next.
    filter: Entity<InputState>,
    /// Why the filter shows nothing, or how many it matched.
    filter_note: Option<(bool, String)>,
    /// What Table shows: the JSON body, or what the filter picks.
    table: Option<reqlo_core::json_table::Table>,
    /// The column Table sorts by, and whether descending.
    table_sort: Option<(usize, bool)>,
    /// Table's rows, in the order shown.
    table_order: Vec<usize>,
    _subscriptions: Vec<Subscription>,
}

/// What the Preview pane shows.
#[derive(Clone)]
enum Preview {
    Image(Arc<Image>),
    /// HTML or a PDF: the app can't draw it, a browser can.
    Page {
        extension: &'static str,
        what: &'static str,
    },
}

/// The preview a whole, finished response gets, if any.
fn preview_for(r: &Response) -> Option<Preview> {
    if r.error.is_some() || r.truncated || r.body.is_empty() {
        return None;
    }
    let ct = r.content_type().to_ascii_lowercase();
    let mime = ct.split(';').next().unwrap_or_default().trim();
    let format = match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/webp" => ImageFormat::Webp,
        "image/gif" => ImageFormat::Gif,
        "image/svg+xml" => ImageFormat::Svg,
        "image/bmp" => ImageFormat::Bmp,
        "text/html" | "application/xhtml+xml" => return Some(Preview::Page { extension: "html", what: "HTML" }),
        "application/pdf" => return Some(Preview::Page { extension: "pdf", what: "PDF" }),
        _ => return None,
    };
    Some(Preview::Image(Arc::new(Image::from_bytes(format, r.body.clone()))))
}

pub enum ResponseEvent {
    /// Make this response the request's mock.
    SaveAsMock { status: u16, content_type: String, body: String },
    /// Show what this response does differently from a saved example.
    Compare { status: u16, content_type: String, body: String },
}

impl EventEmitter<ResponseEvent> for ResponseView {}

/// Why `response` can't become a mock, if it can't.
pub fn mock_problem(response: &Response) -> Option<String> {
    let ct = response.content_type().to_ascii_lowercase();
    if response.error.is_some() || response.status == 0 {
        Some(t!("response.mock_no_response").into_owned())
    } else if ct.contains("event-stream") {
        Some(t!("response.mock_sse").into_owned())
    } else if response.truncated {
        Some(t!("response.mock_too_large").into_owned())
    } else if std::str::from_utf8(&response.body).is_err()
        || ["image/", "audio/", "video/", "application/pdf", "application/octet-stream"]
            .iter()
            .any(|t| ct.starts_with(t))
    {
        Some(t!("response.mock_text_only").into_owned())
    } else {
        None
    }
}

/// Pretty-prints JSON and indents XML; anything else is shown as text
/// (lossy for binary).
pub fn display_body(response: &Response) -> String {
    let text = String::from_utf8_lossy(&response.body);
    let looks_json = response.content_type().contains("json") || text.trim_start().starts_with(['{', '[']);
    if looks_json && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
        return serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.into_owned());
    }
    let ct = response.content_type();
    let looks_xml = (ct.contains("xml") && !ct.contains("html")) || text.trim_start().starts_with("<?xml");
    if looks_xml && let Some(pretty) = reqlo_core::xml_path::pretty(&text) {
        return pretty;
    }
    text.into_owned()
}

/// Lines longer than this aren't wrapped: wrapping one with no spaces to
/// break at (minified JSON) takes the editor seconds.
const MAX_WRAPPED_LINE: usize = 10_000;

/// Puts `text` in `editor`, wrapped unless a line is too long for that.
fn show(editor: &Entity<EditorState>, text: String, language: &str, window: &mut Window, cx: &mut App) {
    let wrap = text.lines().all(|line| line.len() <= MAX_WRAPPED_LINE);
    editor.update(cx, |s, cx| {
        // Emptied first, so the old text isn't laid out again under the
        // new wrapping.
        s.set_value("", window, cx);
        s.set_soft_wrap(wrap, window, cx);
        s.set_highlighter(language, cx);
        s.set_value(text, window, cx);
    });
}

/// The highlighting for a response body, from its Content-Type, or from the
/// text itself when the server didn't say.
pub fn language_for(response: &Response, shown: &str) -> &'static str {
    language_for_type(response.content_type(), shown)
}

/// The highlighting for `shown`, said to be of `content_type`.
pub fn language_for_type(content_type: &str, shown: &str) -> &'static str {
    let ct = content_type.to_ascii_lowercase();
    let start = shown.trim_start();
    if ct.contains("json") || (!ct.contains("html") && start.starts_with(['{', '['])) {
        "json"
    } else if ct.contains("html") {
        "html"
    } else if ct.contains("xml") || start.starts_with("<?xml") {
        "xml"
    } else if ct.contains("javascript") || ct.contains("ecmascript") {
        "javascript"
    } else if ct.contains("css") {
        "css"
    } else if ct.contains("yaml") {
        "yaml"
    } else if ct.contains("graphql") {
        "graphql"
    } else {
        "text"
    }
}

impl ResponseView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let body = cx.new(|cx| EditorState::new(window, cx).language("json").line_number(true).soft_wrap(true));
        let raw = cx.new(|cx| EditorState::new(window, cx).language("json").line_number(true).soft_wrap(true));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t!("response.filter").into_owned()));
        let subscription = cx.subscribe_in(&filter, window, |this: &mut Self, _, e: &InputEvent, window, cx| {
            if let InputEvent::Change = e {
                this.apply_filter(window, cx);
            }
        });
        Self {
            response: None,
            sending: false,
            live: None,
            events: None,
            preview: None,
            scroll: ScrollHandle::new(),
            tab: 0,
            body,
            raw,
            pretty: false,
            binary: false,
            clipped: false,
            big: cx.new(|cx| crate::big_view::BigView::new(window, cx)),
            mockable: false,
            trend: Vec::new(),
            json: None,
            visual: None,
            xml: None,
            shown: String::new(),
            filter,
            filter_note: None,
            table: None,
            table_sort: None,
            table_order: Vec::new(),
            _subscriptions: vec![subscription],
        }
    }

    /// Shows in Body the part of the JSON body the filter picks, or all of
    /// it when the filter is empty.
    fn apply_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.filter.read(cx).value().trim().to_owned();
        if let Some(xml) = &self.xml {
            if path.is_empty() {
                self.filter_note = None;
                show(&self.body, self.shown.clone(), "xml", window, cx);
            } else {
                match reqlo_core::xml_path::select(xml, &path) {
                    Ok(found) => {
                        let n = found.len();
                        self.filter_note =
                            (n > 1).then(|| (false, format!("{n} match{}", if n == 1 { "" } else { "es" })));
                        show(&self.body, found.join("\n"), "xml", window, cx);
                    }
                    Err(e) => self.filter_note = Some((true, e.to_string())),
                }
            }
            return cx.notify();
        }
        let Some(json) = &self.json else { return };
        if path.is_empty() {
            self.filter_note = None;
            show(&self.body, self.shown.clone(), "json", window, cx);
            let table = reqlo_core::json_table::from_value(json);
            self.set_table(table);
        } else {
            match reqlo_core::json_filter::apply(json, &path) {
                Ok(value) => {
                    self.filter_note =
                        value.as_array().filter(|_| path.contains(['*']) || path.contains("..")).map(|list| {
                            (false, format!("{} match{}", list.len(), if list.len() == 1 { "" } else { "es" }))
                        });
                    let text = serde_json::to_string_pretty(&value).unwrap_or_default();
                    show(&self.body, text, "json", window, cx);
                    self.set_table(reqlo_core::json_table::from_value(&value));
                }
                Err(e) => self.filter_note = Some((true, e.to_string())),
            }
        }
        cx.notify();
    }

    /// Shows `table` in Table, staying on the pane that was open when it
    /// is still offered.
    fn set_table(&mut self, table: Option<reqlo_core::json_table::Table>) {
        let open = self.panes().get(self.tab).copied();
        let same_columns = matches!((&self.table, &table), (Some(a), Some(b)) if a.columns == b.columns);
        self.table = table;
        if !same_columns {
            self.table_sort = None;
        }
        self.sort_table();
        self.tab = open.and_then(|open| self.panes().iter().position(|p| *p == open)).unwrap_or(0);
    }

    fn sort_table(&mut self) {
        self.table_order = match (&self.table, self.table_sort) {
            (Some(t), Some((column, descending))) if column < t.columns.len() => t.order(column, descending),
            (Some(t), _) => (0..t.rows.len()).collect(),
            (None, _) => Vec::new(),
        };
    }

    /// A click on a column's header: ascending, then descending, then as
    /// received.
    fn click_column(&mut self, column: usize, cx: &mut Context<Self>) {
        self.table_sort = match self.table_sort {
            Some((c, false)) if c == column => Some((column, true)),
            Some((c, true)) if c == column => None,
            _ => Some((column, false)),
        };
        self.sort_table();
        cx.notify();
    }

    fn copy_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = &self.table else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(table.to_csv(&self.table_order)));
        let n = table.rows.len();
        window.push_notification(Notification::success(plural("response.copied_rows", n)), cx);
    }

    pub fn mockable(mut self) -> Self {
        self.mockable = true;
        self
    }

    pub fn set_sending(&mut self, sending: bool, cx: &mut Context<Self>) {
        self.sending = sending;
        self.live = None;
        cx.notify();
    }

    /// Shows what has arrived of the response being received.
    pub fn set_live(&mut self, live: LiveBody, cx: &mut Context<Self>) {
        if self.sending {
            self.live = Some(live);
            self.scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    fn panes(&self) -> Vec<Pane> {
        let mut panes = self.base_panes().to_vec();
        if self.visual.is_some() {
            panes.insert(0, Pane::Visualize);
        }
        panes
    }

    fn base_panes(&self) -> &'static [Pane] {
        match &self.preview {
            _ if self.events.is_some() => &[Pane::Events, Pane::Body, Pane::Headers],
            Some(Preview::Image(_)) => &[Pane::Preview, Pane::Headers],
            Some(Preview::Page { extension: "pdf", .. }) => &[Pane::Preview, Pane::Headers],
            Some(Preview::Page { .. }) => &[Pane::Body, Pane::Preview, Pane::Headers],
            None if self.binary => &[Pane::Summary, Pane::Headers],
            None if self.pretty && self.table.is_some() => &[Pane::Body, Pane::Table, Pane::Raw, Pane::Headers],
            None if self.pretty => &[Pane::Body, Pane::Raw, Pane::Headers],
            None if self.table.is_some() => &[Pane::Body, Pane::Table, Pane::Headers],
            None => &[Pane::Body, Pane::Headers],
        }
    }

    /// Writes an HTML or PDF body to a temporary file and opens it in the
    /// browser.
    fn open_page(&mut self, extension: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.response else { return };
        let dir = std::env::temp_dir().join("reqlo-preview");
        let path = dir.join(format!("response-{:x}.{extension}", fxhash(&r.body)));
        match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &r.body)) {
            Ok(()) => crate::workbench::open_in_browser(&format!("file://{}", path.display()), cx),
            Err(e) => {
                window.push_notification(Notification::error(t!("response.preview_failed", error = e).into_owned()), cx)
            }
        }
    }

    pub fn set_trend(&mut self, trend: Vec<reqlo_core::trend::Point>, cx: &mut Context<Self>) {
        self.trend = trend;
        cx.notify();
    }

    /// Shows what the post-response script made from the response on
    /// show, opening it.
    pub fn set_visual(&mut self, visual: Option<reqlo_core::visual::Visual>, cx: &mut Context<Self>) {
        let open = self.panes().get(self.tab).copied();
        let had = self.visual.is_some();
        if let Some(r) = &mut self.response {
            r.visual = visual.clone();
        }
        self.visual = visual;
        self.tab = match (had, self.visual.is_some()) {
            (_, true) if !had || open == Some(Pane::Visualize) => 0,
            _ => open.and_then(|open| self.panes().iter().position(|p| *p == open)).unwrap_or(0),
        };
        cx.notify();
    }

    pub fn set_response(&mut self, response: Option<Response>, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.panes();
        self.clipped = response.as_ref().is_some_and(|r| r.body.len() > MAX_SHOWN && r.error.is_none());
        match response.as_ref().filter(|_| self.clipped) {
            Some(r) => {
                let json = language_for_type(r.content_type(), &String::from_utf8_lossy(&r.body[..64])) == "json";
                let body = r.body.clone();
                self.big.update(cx, |b, cx| b.set(body, json, cx));
            }
            None => self.big.update(cx, |b, _| b.clear()),
        }
        let (text, language, raw) = match &response {
            Some(_) if self.clipped => (String::new(), "text", String::new()),
            Some(r) => {
                let text = display_body(r);
                let language = language_for(r, &text);
                (text, language, String::from_utf8_lossy(&r.body).into_owned())
            }
            None => Default::default(),
        };
        self.pretty = matches!(language, "json" | "xml") && raw != text;
        self.binary = response.as_ref().is_some_and(|r| {
            // A big body is checked by its start: the whole would take a while.
            let body = if self.clipped { &r.body[..r.body.len().min(64 * 1024)] } else { &r.body[..] };
            r.error.is_none() && std::str::from_utf8(body).is_err_and(|e| e.error_len().is_some())
        });
        self.json = response
            .as_ref()
            .filter(|r| language == "json" && !self.clipped && r.error.is_none())
            .and_then(|r| serde_json::from_slice(&r.body).ok());
        self.xml = response
            .as_ref()
            .filter(|r| language == "xml" && !self.clipped && r.error.is_none())
            .map(|_| raw.clone())
            .filter(|raw| reqlo_core::xml_path::pretty(raw).is_some());
        let placeholder = if self.xml.is_some() { t!("response.filter_xml") } else { t!("response.filter") };
        self.filter.update(cx, |f, cx| f.set_placeholder(placeholder.into_owned(), window, cx));
        self.shown = text.clone();
        show(&self.body, text, language, window, cx);
        self.table = None;
        if (self.xml.is_some() || self.json.is_some()) && !self.filter.read(cx).value().trim().is_empty() {
            self.apply_filter(window, cx);
        } else {
            self.filter_note = None;
            self.table = self.json.as_ref().and_then(reqlo_core::json_table::from_value);
            self.table_sort = None;
            self.sort_table();
        }
        if self.pretty {
            show(&self.raw, raw, language, window, cx);
        }
        let events = response
            .as_ref()
            .filter(|r| r.error.is_none() && sse::is_event_stream(r.content_type()))
            .map(|r| sse::parse_events(&String::from_utf8_lossy(&r.body)));
        self.events = events;
        self.preview = response.as_ref().and_then(preview_for);
        self.visual = response.as_ref().and_then(|r| r.visual.clone());
        if self.panes() != before {
            self.tab = 0;
        }
        self.response = response;
        self.sending = false;
        self.live = None;
        cx.notify();
    }
}

impl Render for ResponseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut preview = self.preview.is_some().then(|| self.render_preview(cx));
        let mut table = self.table.is_some().then(|| self.render_table(cx));
        let mut visual = self.visual.clone().map(|v| self.render_visual(&v, cx));
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let placeholder = |text: String| {
            div().size_full().flex().items_center().justify_center().text_sm().text_color(muted).child(text)
        };
        if self.sending
            && let Some(live) = self.live.as_ref().filter(|l| !l.text.is_empty())
        {
            return self.render_live(live, cx);
        }
        if self.sending {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .child(Spinner::new())
                .child(div().text_sm().text_color(muted).child(t!("response.sending").into_owned()))
                .into_any_element();
        }
        let Some(r) = &self.response else {
            return placeholder(t!("response.empty").into_owned()).into_any_element();
        };

        let mut status_line = h_flex().gap_3().px_3().py_2().text_sm();
        if r.status > 0 {
            status_line = status_line.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(status_color(r.status, cx))
                    .child(format!("{} {}", r.status, r.status_text)),
            );
        }
        status_line = status_line
            .child(match r.timing {
                Some(timing) => render_timing(r.duration, timing, cx),
                None => div().text_color(muted).child(format_duration(r.duration)).into_any_element(),
            })
            .child(div().text_color(muted).child(format_bytes(r.size)))
            .when(self.trend.len() >= 2, |el| el.child(render_trend(&self.trend, cx)))
            .when(!r.version.is_empty(), |el| {
                el.child(
                    div()
                        .id("http-version")
                        .text_color(muted)
                        .child(r.version.clone())
                        .tooltip(|window, cx| Tooltip::new(t!("response.version").into_owned()).build(window, cx)),
                )
            })
            .when(r.truncated, |el| {
                el.child(div().text_color(theme.warning).child(t!("response.truncated").into_owned()))
            })
            .when(r.mocked, |el| {
                el.child(
                    div()
                        .px_1p5()
                        .rounded_sm()
                        .text_xs()
                        .bg(theme.warning.opacity(0.15))
                        .text_color(theme.warning)
                        .child(t!("response.mocked").into_owned()),
                )
            });
        let find = (r.error.is_none() && !r.body.is_empty() && self.panes().contains(&Pane::Body)).then(|| {
            Button::new("find-in-response")
                .small()
                .ghost()
                .icon(IconName::Search)
                .tooltip(t!("response.find").into_owned())
                .on_click(cx.listener(|this, _, window, cx| this.find(window, cx)))
        });
        let download = (r.error.is_none() && r.status > 0).then(|| {
            Button::new("save-response")
                .small()
                .ghost()
                .icon(Icon::new(crate::assets::Ph::Download))
                .tooltip(if r.truncated {
                    t!("response.save_kept").into_owned()
                } else {
                    t!("response.save_body").into_owned()
                })
                .on_click(cx.listener(|this, _, window, cx| this.save_to_file(window, cx)))
        });
        let save_mock = (self.mockable && !r.mocked).then(|| {
            let problem = mock_problem(r);
            Button::new("save-as-mock")
                .small()
                .ghost()
                .label(t!("response.save_mock").into_owned())
                .disabled(problem.is_some())
                .tooltip(problem.unwrap_or_else(|| t!("response.save_mock_hint").into_owned()))
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(r) = &this.response else { return };
                    cx.emit(ResponseEvent::SaveAsMock {
                        status: r.status,
                        content_type: r.content_type().to_owned(),
                        body: String::from_utf8_lossy(&r.body).into_owned(),
                    });
                }))
        });

        let compare = (self.mockable && !r.mocked && r.error.is_none() && r.status > 0).then(|| {
            Button::new("compare-example")
                .small()
                .ghost()
                .icon(Icon::new(crate::assets::Ph::GitDiff))
                .tooltip(t!("response.compare").into_owned())
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(r) = &this.response else { return };
                    cx.emit(ResponseEvent::Compare {
                        status: r.status,
                        content_type: r.content_type().to_owned(),
                        body: String::from_utf8_lossy(&r.body).into_owned(),
                    });
                }))
        });
        let panes = self.panes();
        let pane = panes.get(self.tab).copied().unwrap_or(Pane::Body);
        let content = if let Some(error) = &r.error {
            div().p_3().text_sm().text_color(theme.danger).child(error.clone()).into_any_element()
        } else if pane == Pane::Events {
            render_events(self.events.as_deref().unwrap_or_default(), None, cx)
        } else if pane == Pane::Body && self.clipped {
            v_flex()
                .size_full()
                .when(r.truncated, |el| {
                    el.child(
                        div().px_3().py_1().text_xs().text_color(muted).child(
                            t!(
                                "response.clipped",
                                shown = crate::theme::format_bytes(r.body.len()),
                                total = crate::theme::format_bytes(r.size),
                            )
                            .into_owned(),
                        ),
                    )
                })
                .child(div().flex_1().min_h_0().child(self.big.clone()))
                .into_any_element()
        } else if pane == Pane::Body && (self.json.is_some() || self.xml.is_some()) {
            v_flex()
                .size_full()
                .child(div().flex_1().min_h_0().child(Editor::new(&self.body).readonly(true).h_full()))
                .child(self.render_filter_bar(cx))
                .into_any_element()
        } else if pane == Pane::Table
            && let Some(table) = table.take()
        {
            v_flex()
                .size_full()
                .child(div().flex_1().min_h_0().child(table))
                .child(self.render_filter_bar(cx))
                .into_any_element()
        } else if pane == Pane::Body {
            div().size_full().child(Editor::new(&self.body).readonly(true).h_full()).into_any_element()
        } else if pane == Pane::Raw {
            div().size_full().child(Editor::new(&self.raw).readonly(true).h_full()).into_any_element()
        } else if pane == Pane::Summary {
            let ct = r.content_type();
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .text_sm()
                .text_color(muted)
                .child(format!(
                    "A binary body: {}{}.",
                    format_bytes(r.body.len()),
                    if ct.is_empty() { String::new() } else { format!(" of {ct}") }
                ))
                .child(
                    Button::new("save-binary")
                        .small()
                        .icon(IconName::ArrowDown)
                        .label(t!("response.save_file").into_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.save_to_file(window, cx))),
                )
                .into_any_element()
        } else if pane == Pane::Visualize
            && let Some(visual) = visual.take()
        {
            visual
        } else if pane == Pane::Preview
            && let Some(preview) = preview.take()
        {
            preview
        } else {
            v_flex()
                .id("response-headers")
                .size_full()
                .overflow_y_scroll()
                .p_3()
                .gap_1()
                .children(r.headers.iter().map(|(k, v)| {
                    h_flex()
                        .gap_3()
                        .text_sm()
                        .child(div().w(px(220.)).flex_none().text_color(muted).child(k.clone()))
                        .child(div().flex_1().child(v.clone()))
                }))
                .into_any_element()
        };

        v_flex()
            .size_full()
            .child(
                h_flex().justify_between().border_b_1().border_color(theme.border).child(status_line).child(
                    h_flex()
                        .gap_2()
                        .px_3()
                        .children(find)
                        .children(download)
                        .children(compare)
                        .children(save_mock)
                        .child(
                            TabBar::new("response-tabs")
                                .small()
                                .selected_index(self.tab)
                                .children(panes.iter().map(|pane| {
                                    Tab::new().label(match pane {
                                        Pane::Events => format!("Events {}", self.events.as_ref().map_or(0, Vec::len)),
                                        Pane::Preview => "Preview".into(),
                                        Pane::Body if self.pretty => "Pretty".into(),
                                        Pane::Body if self.panes()[0] != Pane::Body => "Raw".into(),
                                        Pane::Body => "Body".into(),
                                        Pane::Table => "Table".into(),
                                        Pane::Raw => "Raw".into(),
                                        Pane::Summary => "Summary".into(),
                                        Pane::Headers => format!("Headers {}", r.headers.len()),
                                        Pane::Visualize => "Visualize".into(),
                                    })
                                }))
                                .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                    this.tab = *ix;
                                    cx.notify();
                                })),
                        ),
                ),
            )
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }
}

impl ResponseView {
    fn render_filter_bar(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let note = self.filter_note.clone().map(|(bad, text)| {
            div().flex_none().text_xs().text_color(if bad { theme.danger } else { muted }).child(text)
        });
        h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .py_1()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div().flex_1().child(
                    Input::new(&self.filter)
                        .xsmall()
                        .prefix(Icon::new(IconName::Search).xsmall().text_color(muted))
                        .cleanable(true),
                ),
            )
            .children(note)
            .into_any_element()
    }

    fn render_visual(&self, visual: &reqlo_core::visual::Visual, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::component::chart::{BarChart, LineChart, PieChart};
        use reqlo_core::visual::{ChartKind, Visual};
        let theme = cx.theme();
        let (muted, border, header_bg) = (theme.muted_foreground, theme.border, theme.muted);
        let palette = [theme.chart_1, theme.chart_2, theme.chart_3, theme.chart_4, theme.chart_5];
        let heading = |title: &str| {
            (!title.is_empty()).then(|| div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
        };
        let number = |v: f64| {
            if v.fract() == 0. && v.abs() < 1e15 { format!("{v:.0}") } else { format!("{v:.2}") }
        };
        let body = match visual {
            Visual::Html { .. } => v_flex()
                .gap_2()
                .items_start()
                .child(div().text_sm().text_color(muted).child(t!("response.visual_page").into_owned()))
                .child(
                    Button::new("open-visual")
                        .small()
                        .primary()
                        .icon(IconName::ExternalLink)
                        .label(t!("response.visual_open").into_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.open_visual(window, cx))),
                )
                .into_any_element(),
            Visual::Table { title, columns, rows } => {
                let cell = |w: f32| {
                    div().flex_none().w(px(w)).px_2().py_1().overflow_hidden().whitespace_nowrap().text_ellipsis()
                };
                let width = TABLE_COLUMN * columns.len() as f32;
                v_flex()
                    .size_full()
                    .gap_2()
                    .children(heading(title))
                    .child(
                        div().id("visual-table").flex_1().min_h_0().overflow_scroll().child(
                            v_flex()
                                .w(px(width))
                                .child(
                                    h_flex()
                                        .border_b_1()
                                        .border_color(border)
                                        .bg(header_bg)
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .children(columns.iter().map(|c| cell(TABLE_COLUMN).child(c.clone()))),
                                )
                                .children(rows.iter().map(|row| {
                                    h_flex()
                                        .border_b_1()
                                        .border_color(border)
                                        .text_xs()
                                        .children(row.iter().map(|c| cell(TABLE_COLUMN).child(c.clone())))
                                })),
                        ),
                    )
                    .into_any_element()
            }
            Visual::Chart { points, .. } if points.is_empty() => {
                div().text_sm().text_color(muted).child(t!("response.visual_empty").into_owned()).into_any_element()
            }
            Visual::Chart { kind, title, points } => {
                let data: Vec<(usize, String, f64)> =
                    points.iter().enumerate().map(|(i, (l, v))| (i, l.clone(), *v)).collect();
                let chart = match kind {
                    ChartKind::Bar => BarChart::new(data)
                        .band(|(_, l, _)| SharedString::from(l.clone()))
                        .value(|(_, _, v)| *v)
                        .fill(move |_, _, _, _| palette[0])
                        .value_axis(true)
                        .value_tick_format(number)
                        .tooltip_title(|(_, l, _)| SharedString::from(l.clone()))
                        .tooltip_value(move |_, v| SharedString::from(number(v)))
                        .into_any_element(),
                    ChartKind::Line => LineChart::new(data)
                        .x(|(_, l, _)| SharedString::from(l.clone()))
                        .y(|(_, _, v)| *v)
                        .stroke(palette[0])
                        .linear()
                        .dot()
                        .y_axis(true)
                        .y_tick_format(number)
                        .tooltip_title(|(_, l, _)| SharedString::from(l.clone()))
                        .tooltip_value(move |_, v| SharedString::from(number(v)))
                        .into_any_element(),
                    ChartKind::Pie => {
                        let total: f64 = data.iter().map(|(_, _, v)| v.max(0.)).sum();
                        let legend = h_flex().flex_wrap().gap_3().text_xs().children(data.iter().map(|(i, l, v)| {
                            let share = if total > 0. { v.max(0.) / total * 100. } else { 0. };
                            h_flex()
                                .gap_1()
                                .child(div().size_2().rounded_full().bg(palette[i % palette.len()]))
                                .child(format!("{l} · {} ({share:.0}%)", number(*v)))
                        }));
                        v_flex()
                            .size_full()
                            .gap_2()
                            .child(
                                div().flex_1().min_h_0().child(
                                    PieChart::new(data.clone())
                                        .value(|(_, _, v)| v.max(0.) as f32)
                                        .color(move |(i, _, _)| palette[i % palette.len()])
                                        .inner_radius_ratio(0.5)
                                        .pad_angle(0.02)
                                        .tooltip_name(|(_, l, _)| SharedString::from(l.clone()))
                                        .tooltip_value(move |_, v, share| {
                                            SharedString::from(format!("{} ({:.0}%)", number(v as f64), share * 100.))
                                        }),
                                ),
                            )
                            .child(legend)
                            .into_any_element()
                    }
                };
                v_flex()
                    .size_full()
                    .gap_2()
                    .children(heading(title))
                    .child(div().flex_1().min_h_0().max_h(px(420.)).child(chart))
                    .into_any_element()
            }
        };
        div().size_full().p_3().child(body).into_any_element()
    }

    /// Fills the script's template and opens the page in the browser.
    fn open_visual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reqlo_core::visual::Visual::Html { template, data }) = &self.visual else { return };
        let page = reqlo_core::visual::page(template, data);
        let dir = std::env::temp_dir().join("reqlo-preview");
        let path = dir.join(format!("visualize-{:x}.html", fxhash(page.as_bytes())));
        match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, page)) {
            Ok(()) => crate::workbench::open_in_browser(&format!("file://{}", path.display()), cx),
            Err(e) => {
                window.push_notification(Notification::error(t!("response.preview_failed", error = e).into_owned()), cx)
            }
        }
    }

    fn render_table(&self, cx: &mut Context<Self>) -> AnyElement {
        use reqlo_core::json_table::Cell;
        let Some(table) = &self.table else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, border, header_bg) = (theme.muted_foreground, theme.border, theme.muted);
        let width = TABLE_INDEX + TABLE_COLUMN * table.columns.len() as f32;
        let cell =
            |w: f32| div().flex_none().w(px(w)).px_2().py_1().overflow_hidden().whitespace_nowrap().text_ellipsis();
        let header = h_flex()
            .border_b_1()
            .border_color(border)
            .bg(header_bg)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .child(cell(TABLE_INDEX).text_color(muted).child("#"))
            .children(table.columns.iter().enumerate().map(|(ix, name)| {
                let arrow = match self.table_sort {
                    Some((c, false)) if c == ix => " ↑",
                    Some((c, true)) if c == ix => " ↓",
                    _ => "",
                };
                cell(TABLE_COLUMN)
                    .id(("table-column", ix))
                    .cursor_pointer()
                    .hover(|s| s.text_color(muted))
                    .child(format!("{name}{arrow}"))
                    .on_click(cx.listener(move |this, _, _, cx| this.click_column(ix, cx)))
            }));
        let rows = self.table_order.iter().take(MAX_TABLE_ROWS).map(|&r| {
            h_flex()
                .border_b_1()
                .border_color(border)
                .text_xs()
                .child(cell(TABLE_INDEX).text_color(muted).child((r + 1).to_string()))
                .children(table.rows[r].iter().map(|c| {
                    let el = cell(TABLE_COLUMN).child(c.text().to_owned());
                    match c {
                        Cell::Missing | Cell::Null | Cell::Nested(_) => el.text_color(muted),
                        _ => el,
                    }
                }))
        });
        let total = table.rows.len();
        let mut summary = t!(
            "response.table_size",
            rows = plural("response.rows", total),
            columns = plural("response.columns", table.columns.len())
        )
        .into_owned();
        if total > MAX_TABLE_ROWS {
            summary += &t!("response.table_cut", n = MAX_TABLE_ROWS);
        }
        v_flex()
            .size_full()
            .child(
                h_flex().flex_none().justify_between().px_3().py_1().text_xs().text_color(muted).child(summary).child(
                    Button::new("copy-csv")
                        .xsmall()
                        .ghost()
                        .icon(IconName::Copy)
                        .label(t!("response.copy_csv").into_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.copy_csv(window, cx))),
                ),
            )
            .child(
                div()
                    .id("json-table")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .border_t_1()
                    .border_color(border)
                    .child(v_flex().flex_none().w(px(width)).child(header).children(rows)),
            )
            .into_any_element()
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        match self.preview.clone() {
            Some(Preview::Image(image)) => div()
                .size_full()
                .p_4()
                .flex()
                .items_center()
                .justify_center()
                .child(img(image).max_w_full().max_h_full().object_fit(ObjectFit::ScaleDown))
                .into_any_element(),
            Some(Preview::Page { extension, what }) => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(t!("response.cant_draw", what = what).into_owned())
                .child(
                    Button::new("open-preview")
                        .small()
                        .icon(IconName::ExternalLink)
                        .label(t!("response.open_browser").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| this.open_page(extension, window, cx))),
                )
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// The body so far, as events for a stream, else as text.
    fn render_live(&self, live: &LiveBody, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let banner = h_flex()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(div().size(px(6.)).rounded_full().bg(theme.info))
            .child(t!("response.receiving", size = format_bytes(live.size)).into_owned());
        let content = if sse::is_event_stream(&live.content_type) {
            render_events(&sse::parse_events(&live.text), Some(&self.scroll), cx)
        } else {
            let end = live.text.floor_char_boundary(MAX_LIVE_TEXT);
            div()
                .id("live-body")
                .track_scroll(&self.scroll)
                .size_full()
                .overflow_y_scroll()
                .p_3()
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .child(live.text[..end].to_owned())
                .into_any_element()
        };
        v_flex().size_full().child(banner).child(div().flex_1().min_h_0().child(content)).into_any_element()
    }
}

/// A stream's events as cards: number, name and id, then the data.
fn render_events(events: &[SseEvent], scroll: Option<&ScrollHandle>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    if events.is_empty() {
        return div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(t!("response.no_events").into_owned())
            .into_any_element();
    }
    let mono = theme.mono_font_family.clone();
    let pill = |text: String, strong: bool| {
        div()
            .px_1p5()
            .rounded_full()
            .font_family(mono.clone())
            .text_xs()
            .bg(if strong { theme.accent } else { theme.muted })
            .text_color(if strong { theme.foreground } else { theme.muted_foreground })
            .child(text)
    };
    let shown = &events[..events.len().min(MAX_EVENTS)];
    v_flex()
        .id("sse-events")
        .when_some(scroll, |el, s| el.track_scroll(s))
        .size_full()
        .overflow_y_scroll()
        .children(shown.iter().enumerate().map(|(ix, event)| {
            v_flex()
                .gap_1p5()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(theme.border.opacity(0.7))
                .child(
                    h_flex()
                        .gap_2()
                        .child(pill(format!("#{}", ix + 1), false))
                        .when_some(event.event.clone(), |el, name| el.child(pill(name, true)))
                        .when_some(event.id.clone(), |el, id| {
                            el.child(
                                div()
                                    .font_family(mono.clone())
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("id: {id}")),
                            )
                        }),
                )
                .child(div().font_family(mono.clone()).text_xs().child(sse::display_data(&event.data)))
        }))
        .when(events.len() > MAX_EVENTS, |el| {
            el.child(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t!("response.events_cut", shown = MAX_EVENTS, total = events.len()).into_owned()),
            )
        })
        .into_any_element()
}

/// A short, stable name for a body's temporary file.
fn fxhash(bytes: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// A phase's length: tenths of a millisecond below ten, where a local
/// connect lands.
fn format_phase(d: std::time::Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 10.0 { format!("{ms:.1} ms") } else { format_duration(d) }
}

/// How the request's recent sends went: a line of their times, the failed
/// ones marked, with the median, the p95 and the failures above it.
fn render_trend(points: &[reqlo_core::trend::Point], cx: &App) -> AnyElement {
    use gpui_kit::component::chart::BarChart;
    let theme = cx.theme();
    let (ok, bad, muted) = (theme.chart_2, theme.danger, theme.muted_foreground);
    let summary = reqlo_core::trend::summary(points);
    let data: Vec<(usize, reqlo_core::trend::Point)> = points.iter().cloned().enumerate().collect();
    let now = reqlo_core::model::now_ms();
    let ms = |v: f64| format_duration(std::time::Duration::from_secs_f64(v / 1000.0));
    let head = format!(
        "{} · {} {} · p95 {} · {}",
        crate::i18n::plural("trend.sends", summary.count),
        t!("trend.median").into_owned(),
        ms(summary.median_ms),
        ms(summary.p95_ms),
        crate::i18n::plural("trend.failed", summary.failed),
    );
    Popover::new("trend-popover")
        .trigger(
            Button::new("trend")
                .xsmall()
                .ghost()
                .icon(Icon::new(crate::assets::Ph::ChartLine))
                .tooltip(t!("trend.hint").into_owned()),
        )
        .content(move |_, _, _| {
            let data = data.clone();
            v_flex()
                .gap_2()
                .p_1()
                .w(px(420.))
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("trend.title").into_owned()))
                .child(div().text_xs().text_color(muted).child(head.clone()))
                .child(
                    div().h(px(160.)).child(
                        BarChart::new(data)
                            .band(|(i, _)| SharedString::from((i + 1).to_string()))
                            .value(|(_, p)| p.ms)
                            .fill(move |(_, p), _, _, _| if p.ok { ok } else { bad })
                            .label_axis(false)
                            .value_axis(true)
                            .value_tick_format(ms)
                            .tooltip_title(move |(_, p)| {
                                let at = crate::i18n::ago(p.at, now);
                                SharedString::from(match p.status {
                                    Some(s) => format!("{s} · {at}"),
                                    None => format!("{} · {at}", t!("trend.no_status")),
                                })
                            })
                            .tooltip_value(move |_, v| SharedString::from(ms(v))),
                    ),
                )
                .into_any_element()
        })
        .into_any_element()
}

/// The duration, opening where it went: a waterfall of the send's phases.
fn render_timing(total: std::time::Duration, timing: reqlo_http::Timing, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let colors = [theme.chart_1, theme.chart_2, theme.chart_3, theme.chart_4, theme.chart_5];
    let phases: Vec<(&str, std::time::Duration, Hsla)> = [
        ("DNS lookup", timing.dns),
        ("TCP connect", timing.tcp),
        ("TLS handshake", timing.tls),
        ("Waiting (TTFB)", Some(timing.waiting)),
        ("Download", Some(timing.download)),
    ]
    .into_iter()
    .zip(colors)
    .filter_map(|((name, d), color)| d.map(|d| (name, d, color)))
    .collect();
    let sum: f32 = phases.iter().map(|(_, d, _)| d.as_secs_f32()).sum::<f32>().max(f32::EPSILON);
    let note = if timing.reused {
        t!("response.reused").into_owned()
    } else if timing.tls.is_none() {
        t!("response.new_plain").into_owned()
    } else {
        t!("response.new_connection").into_owned()
    };
    const BAR: f32 = 160.;
    Popover::new("timing-popover")
        .trigger(
            Button::new("timing")
                .xsmall()
                .ghost()
                .label(format_duration(total))
                .tooltip(t!("response.timing_hint").into_owned()),
        )
        .content(move |_, _, _| {
            let mut start = 0f32;
            let rows = phases.iter().map(|(name, d, color)| {
                let share = d.as_secs_f32() / sum;
                let offset = start * BAR;
                start += share;
                h_flex()
                    .gap_3()
                    .text_xs()
                    .child(div().w(px(100.)).child(name.to_string()))
                    .child(
                        div().w(px(BAR)).h(px(8.)).relative().child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(offset))
                                .h_full()
                                .w(px((share * BAR).max(2.)))
                                .rounded_sm()
                                .bg(*color),
                        ),
                    )
                    .child(div().w(px(64.)).text_right().text_color(muted).child(format_phase(*d)))
            });
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .justify_between()
                        .text_sm()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t!("response.timing").into_owned()))
                        .child(div().text_color(muted).child(format_duration(total))),
                )
                .children(rows)
                .child(div().w(px(348.)).text_xs().text_color(muted).child(note.clone()))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{language_for, mock_problem};
    use crate::net::Response;

    fn response(content_type: Option<&str>) -> Response {
        Response {
            headers: content_type.map(|ct| ("Content-Type".to_string(), ct.to_string())).into_iter().collect(),
            ..Response::default()
        }
    }

    #[test]
    fn picks_highlighting_from_the_content_type() {
        let cases = [
            (Some("application/json; charset=utf-8"), "", "json"),
            (Some("application/problem+json"), "", "json"),
            (Some("text/html"), "<!doctype html>", "html"),
            (Some("application/xml"), "", "xml"),
            (Some("application/atom+xml"), "", "xml"),
            (Some("text/javascript"), "", "javascript"),
            (Some("text/plain"), "hello", "text"),
            (None, "  {\"a\": 1}", "json"),
            (None, "<?xml version=\"1.0\"?><a/>", "xml"),
            (None, "plain", "text"),
        ];
        for (ct, body, want) in cases {
            assert_eq!(language_for(&response(ct), body), want, "{ct:?} {body:?}");
        }
    }

    #[test]
    fn only_a_whole_text_response_can_become_a_mock() {
        let ok = Response { status: 200, body: b"{}".to_vec(), ..response(Some("application/json")) };
        assert_eq!(mock_problem(&ok), None);
        let failed = Response { error: Some("refused".into()), ..Response::default() };
        assert!(mock_problem(&failed).is_some());
        assert!(mock_problem(&Response { truncated: true, ..ok.clone() }).is_some());
        assert!(mock_problem(&Response { status: 200, ..response(Some("image/png")) }).is_some());
        assert!(mock_problem(&Response { body: vec![0xff, 0xfe], ..ok.clone() }).is_some());
        assert!(mock_problem(&Response { status: 200, ..response(Some("text/event-stream")) }).is_some());
    }
}
