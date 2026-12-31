//! Takes the response pane's place for a WebSocket request: the
//! connection's state and a log of the messages each way, a composer, and
//! the request's saved messages as one-click sends.

use rust_i18n::t;
use std::collections::{HashMap, VecDeque};

use futures_util::StreamExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::WsMessageDraft;
use reqlo_http::ws::{WsCommand, WsEvent};

use crate::net::WsConnection;

/// Older entries are dropped past this many, so a chatty feed can't eat memory.
pub const LOG_LIMIT: usize = 2000;
/// Longer messages are cut short in the log.
const SHOWN_CHARS: usize = 4000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WsStatus {
    #[default]
    Idle,
    Connecting,
    Open,
    Closing,
    Closed,
}

impl WsStatus {
    fn label(self) -> String {
        match self {
            WsStatus::Idle => t!("ws.idle").into_owned(),
            WsStatus::Connecting => t!("ws.connecting").into_owned(),
            WsStatus::Open => t!("ws.open").into_owned(),
            WsStatus::Closing => t!("ws.closing").into_owned(),
            WsStatus::Closed => t!("ws.closed").into_owned(),
        }
    }

    /// Connecting or connected: what Disconnect applies to.
    pub fn is_live(self) -> bool {
        matches!(self, WsStatus::Connecting | WsStatus::Open | WsStatus::Closing)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Sent,
    Received,
    System,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Sent,
    Received,
    System,
}

const FILTERS: [(Filter, &str); 4] =
    [(Filter::All, "All"), (Filter::Sent, "Sent"), (Filter::Received, "Received"), (Filter::System, "System")];

struct Entry {
    direction: Direction,
    text: SharedString,
    at: SharedString,
    error: bool,
}

#[derive(Default)]
struct Session {
    status: WsStatus,
    url: String,
    entries: VecDeque<Entry>,
    dropped: usize,
    connection: Option<WsConnection>,
    /// Tells a closed connection's late events from the current one's.
    generation: u64,
}

impl Session {
    fn push(&mut self, direction: Direction, text: impl Into<String>, error: bool) {
        let mut text: String = text.into();
        if text.chars().count() > SHOWN_CHARS {
            let cut: String = text.chars().take(SHOWN_CHARS).collect();
            text = format!("{cut}… ({} more characters)", text.chars().count() - SHOWN_CHARS);
        }
        let at = jiff::ZonedDateTime::now().strftime("%H:%M:%S").to_string();
        self.entries.push_back(Entry { direction, text: text.into(), at: at.into(), error });
        if self.entries.len() > LOG_LIMIT {
            self.entries.pop_front();
            self.dropped += 1;
        }
    }
}

pub enum WsConsoleEvent {
    /// A request's connection changed state.
    Status(String, WsStatus),
}

impl EventEmitter<WsConsoleEvent> for WsConsole {}

pub struct WsConsole {
    sessions: HashMap<String, Session>,
    current: Option<String>,
    has_url: bool,
    /// How a message is written, when it isn't a raw frame (Socket.IO's
    /// `event data`, MQTT's `topic payload`).
    compose_hint: Option<String>,
    drafts: Vec<WsMessageDraft>,
    filter: Filter,
    search: Entity<InputState>,
    composer: Entity<TextareaState>,
    scroll: ScrollHandle,
    generations: u64,
    _subscriptions: Vec<Subscription>,
}

impl WsConsole {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("ws.filter").into_owned()));
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder(t!("ws.compose").into_owned())
        });
        let subs = vec![
            cx.subscribe_in(&search, window, |_, _, e: &InputEvent, _, cx| {
                if let InputEvent::Change = e {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&composer, window, |this, _, e: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    this.submit(window, cx);
                }
            }),
        ];
        Self {
            sessions: HashMap::new(),
            current: None,
            has_url: false,
            compose_hint: None,
            drafts: Vec::new(),
            filter: Filter::All,
            search,
            composer,
            scroll: ScrollHandle::new(),
            generations: 0,
            _subscriptions: subs,
        }
    }

    /// Shows a request's connection, with its saved messages.
    pub fn show(
        &mut self,
        id: &str,
        has_url: bool,
        compose_hint: Option<String>,
        drafts: &[WsMessageDraft],
        cx: &mut Context<Self>,
    ) {
        self.compose_hint = compose_hint;
        if self.current.as_deref() != Some(id) {
            self.current = Some(id.to_owned());
            self.scroll.scroll_to_bottom();
        }
        self.has_url = has_url;
        self.drafts = drafts.to_vec();
        cx.notify();
    }

    pub fn status(&self, id: &str) -> WsStatus {
        self.sessions.get(id).map(|s| s.status).unwrap_or_default()
    }

    /// Requests with a connection open or opening.
    pub fn live(&self) -> impl Iterator<Item = &str> {
        self.sessions.iter().filter(|(_, s)| s.status.is_live()).map(|(id, _)| id.as_str())
    }

    fn set_status(&mut self, id: &str, status: WsStatus, cx: &mut Context<Self>) {
        if let Some(s) = self.sessions.get_mut(id) {
            s.status = status;
        }
        cx.emit(WsConsoleEvent::Status(id.to_owned(), status));
    }

    /// Starts showing a connection that has just been opened.
    pub fn attach(
        &mut self,
        id: &str,
        url: String,
        mut connection: WsConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.generations += 1;
        let generation = self.generations;
        let Some(mut events) = connection.events.take() else { return };
        let session = self.sessions.entry(id.to_owned()).or_default();
        session.push(Direction::System, format!("Connecting to {url}"), false);
        session.url = url;
        session.connection = Some(connection);
        session.generation = generation;
        self.set_status(id, WsStatus::Connecting, cx);
        self.follow(id);
        let id = id.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let alive = this.update(cx, |this, cx| this.on_event(&id, generation, event, cx)).is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn on_event(&mut self, id: &str, generation: u64, event: WsEvent, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get_mut(id).filter(|s| s.generation == generation) else { return };
        let status = match event {
            WsEvent::Open { protocol } => {
                let with = protocol.map(|p| format!(" using {p}")).unwrap_or_default();
                session.push(Direction::System, format!("Connected{with}"), false);
                Some(WsStatus::Open)
            }
            WsEvent::Text(text) => {
                session.push(Direction::Received, text, false);
                None
            }
            WsEvent::Binary(bytes) => {
                session.push(Direction::Received, format!("Binary message, {} bytes", bytes.len()), false);
                None
            }
            WsEvent::Error(message) => {
                session.push(Direction::System, message, true);
                None
            }
            WsEvent::Closed { code, reason } => {
                let detail = match (code, reason.is_empty()) {
                    (Some(c), false) => format!(" (code {c}: {reason})"),
                    (Some(c), true) => format!(" (code {c})"),
                    _ => String::new(),
                };
                session.push(Direction::System, format!("Disconnected{detail}"), false);
                session.connection = None;
                Some(WsStatus::Closed)
            }
        };
        if let Some(status) = status {
            self.set_status(id, status, cx);
        }
        self.follow(id);
        cx.notify();
    }

    /// Closes a request's connection, or gives up on opening it.
    pub fn disconnect(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get_mut(id) else { return };
        match session.status {
            WsStatus::Connecting => {
                if let Some(c) = session.connection.take() {
                    c.abort();
                }
                session.push(Direction::System, "Cancelled before the connection opened.", false);
                self.set_status(id, WsStatus::Closed, cx);
            }
            WsStatus::Open => {
                if let Some(c) = &session.connection {
                    let _ = c.commands.send(WsCommand::Close);
                }
                self.set_status(id, WsStatus::Closing, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn send_text(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.current.clone() else { return false };
        let Some(session) = self.sessions.get_mut(&id) else { return false };
        let Some(connection) = session.connection.as_ref().filter(|_| session.status == WsStatus::Open) else {
            return false;
        };
        if connection.commands.send(WsCommand::Text(text.clone())).is_err() {
            return false;
        }
        session.push(Direction::Sent, text, false);
        self.follow(&id);
        cx.notify();
        true
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        if self.send_text(text, cx) {
            self.composer.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    /// Keeps the newest message in view.
    fn follow(&self, id: &str) {
        if self.current.as_deref() == Some(id) {
            self.scroll.scroll_to_bottom();
        }
    }

    fn render_log(&self, session: Option<&Session>, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let status = session.map(|s| s.status).unwrap_or_default();
        let total = session.map_or(0, |s| s.entries.len());
        let empty = |title: String, detail: String| {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .px_6()
                .child(div().text_sm().text_color(muted).child(title))
                .child(div().text_xs().text_color(muted).child(detail))
                .into_any_element()
        };
        if total == 0 {
            let detail = match status {
                WsStatus::Open => t!("ws.open_hint").into_owned(),
                _ if self.has_url => t!("ws.connect_hint").into_owned(),
                _ => t!("ws.url_hint").into_owned(),
            };
            let title = if status == WsStatus::Connecting {
                t!("ws.connecting").into_owned()
            } else {
                t!("ws.empty").into_owned()
            };
            return empty(title, detail);
        }
        let needle = self.search.read(cx).value().trim().to_lowercase();
        let shown: Vec<&Entry> = session
            .into_iter()
            .flat_map(|s| s.entries.iter())
            .filter(|e| match self.filter {
                Filter::All => true,
                Filter::Sent => e.direction == Direction::Sent,
                Filter::Received => e.direction == Direction::Received,
                Filter::System => e.direction == Direction::System,
            })
            .filter(|e| needle.is_empty() || e.text.to_lowercase().contains(&needle))
            .collect();
        if shown.is_empty() {
            return empty(format!("No messages match this filter. {total} hidden."), String::new());
        }
        let dropped = session.map_or(0, |s| s.dropped);
        let mono = theme.mono_font_family.clone();
        let (success, primary, danger, border) = (theme.success, theme.primary, theme.danger, theme.border);
        let foreground = theme.foreground;
        div()
            .id("ws-log")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                v_flex()
                    .when(dropped > 0, |el| {
                        el.child(
                            div()
                                .px_3()
                                .py_1()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("{dropped} older messages were dropped to keep the last {LOG_LIMIT}.")),
                        )
                    })
                    .children(shown.into_iter().map(|e| {
                        let (icon, color) = match e.direction {
                            Direction::Sent => (IconName::ArrowUp, success),
                            Direction::Received => (IconName::ArrowDown, primary),
                            Direction::System if e.error => (IconName::CircleX, danger),
                            Direction::System => (IconName::Info, muted),
                        };
                        let text_color = match e.direction {
                            Direction::System if e.error => danger,
                            Direction::System => muted,
                            _ => foreground,
                        };
                        h_flex()
                            .items_start()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(border)
                            .child(
                                div()
                                    .flex_none()
                                    .pt_0p5()
                                    .text_xs()
                                    .text_color(muted)
                                    .font_family(mono.clone())
                                    .child(e.at.clone()),
                            )
                            .child(div().flex_none().pt_0p5().child(Icon::new(icon).small().text_color(color)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(text_color)
                                    .when(e.direction != Direction::System, |el| el.font_family(mono.clone()))
                                    .child(e.text.clone()),
                            )
                    })),
            )
            .into_any_element()
    }
}

impl Render for WsConsole {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.current.as_ref().and_then(|id| self.sessions.get(id));
        let status = session.map(|s| s.status).unwrap_or_default();
        let is_open = status == WsStatus::Open;
        let (sent, received) = session.map_or((0, 0), |s| {
            s.entries.iter().fold((0, 0), |(a, b), e| match e.direction {
                Direction::Sent => (a + 1, b),
                Direction::Received => (a, b + 1),
                Direction::System => (a, b),
            })
        });
        let has_entries = session.is_some_and(|s| !s.entries.is_empty());
        let url = session.map(|s| s.url.clone()).filter(|u| !u.is_empty() && status.is_live());
        let log = self.render_log(session, cx);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let dot = match status {
            WsStatus::Open => theme.success,
            WsStatus::Connecting | WsStatus::Closing => theme.warning,
            WsStatus::Idle | WsStatus::Closed => muted,
        };
        let mono = theme.mono_font_family.clone();

        let status_bar = h_flex()
            .gap_3()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(border)
            .text_xs()
            .child(
                h_flex()
                    .gap_1p5()
                    .child(div().size(px(8.)).rounded_full().bg(dot))
                    .child(div().text_sm().child(status.label())),
            )
            .children(
                url.map(|u| div().max_w(px(260.)).truncate().text_color(muted).font_family(mono.clone()).child(u)),
            )
            .child(
                h_flex()
                    .gap_1()
                    .text_color(muted)
                    .child(Icon::new(IconName::ArrowUp).xsmall())
                    .child(sent.to_string())
                    .child(Icon::new(IconName::ArrowDown).xsmall())
                    .child(received.to_string()),
            )
            .child(div().flex_1())
            .child(div().w(px(150.)).child(Input::new(&self.search).xsmall()))
            .child(h_flex().gap_0p5().children(FILTERS.iter().map(|(filter, label)| {
                let selected = self.filter == *filter;
                Button::new(SharedString::from(format!("ws-filter-{label}")))
                    .xsmall()
                    .label(*label)
                    .when(selected, |b| b.outline())
                    .when(!selected, |b| b.ghost())
                    .on_click(cx.listener({
                        let filter = *filter;
                        move |this, _, _, cx| {
                            this.filter = filter;
                            cx.notify();
                        }
                    }))
            })))
            .child(
                Button::new("ws-clear")
                    .xsmall()
                    .ghost()
                    .label(t!("history.clear").into_owned())
                    .disabled(!has_entries)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.current.as_ref().and_then(|id| this.sessions.get_mut(id)) {
                            s.entries.clear();
                            s.dropped = 0;
                        }
                        cx.notify();
                    })),
            );

        let drafts = (!self.drafts.is_empty()).then(|| {
            h_flex()
                .flex_wrap()
                .gap_1p5()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(border)
                .child(div().text_xs().text_color(muted).child(t!("ws.saved").into_owned()))
                .children(self.drafts.iter().enumerate().map(|(ix, draft)| {
                    let body = draft.body.clone();
                    let name = if draft.name.trim().is_empty() {
                        t!("tabs.untitled").into_owned()
                    } else {
                        draft.name.clone()
                    };
                    Button::new(("ws-draft", ix))
                        .xsmall()
                        .outline()
                        .label(name)
                        .disabled(!is_open || body.is_empty())
                        .tooltip(body.chars().take(200).collect::<String>())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send_text(body.clone(), cx);
                        }))
                }))
        });

        let composer = h_flex()
            .items_end()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(border)
            .child(
                v_flex()
                    .flex_1()
                    .gap_1()
                    .children(self.compose_hint.clone().map(|hint| div().text_xs().text_color(muted).child(hint)))
                    .child(Textarea::new(&self.composer).disabled(!is_open)),
            )
            .child(
                Button::new("ws-send")
                    .primary()
                    .small()
                    .label(t!("request.send").into_owned())
                    .disabled(!is_open)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            );

        v_flex()
            .size_full()
            .child(status_bar)
            .child(div().flex_1().min_h_0().child(log))
            .children(drafts)
            .child(composer)
    }
}
