//! The collection runner: every request under a collection or folder, sent
//! one after another, each with what its checks made of the response.

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::runner;

pub enum RunnerEvent {
    /// Run the same target again, with the options as they are now.
    Run,
    Stop,
    /// Open this request.
    Open(String),
}

#[derive(Clone)]
pub enum RowState {
    Pending,
    Running,
    Done { result: runner::Result, passed: bool },
}

pub struct Row {
    pub id: String,
    pub name: String,
    pub badge: (SharedString, Hsla),
    pub state: RowState,
}

pub struct RunnerView {
    kind: &'static str,
    label: String,
    rows: Vec<Row>,
    /// Lays out only the rows on screen: a run can hold thousands.
    list: ListState,
    skipped: usize,
    running: bool,
    /// Why the run ended before its last request.
    stopped: Option<String>,
    delay: Entity<InputState>,
    stop_on_failure: bool,
}

impl EventEmitter<RunnerEvent> for RunnerView {}

impl RunnerView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            kind: "Collection",
            label: String::new(),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            skipped: 0,
            running: false,
            stopped: None,
            delay: cx.new(|cx| InputState::new(window, cx).placeholder("0")),
            stop_on_failure: false,
        }
    }

    pub fn has_run(&self) -> bool {
        !self.label.is_empty()
    }

    /// The pause between requests in milliseconds, and whether to stop at
    /// the first failure.
    pub fn options(&self, cx: &App) -> (u64, bool) {
        (runner::parse_delay(&self.delay.read(cx).value()), self.stop_on_failure)
    }

    pub fn set_options(&mut self, delay: u64, stop_on_failure: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = if delay == 0 { String::new() } else { delay.to_string() };
        self.delay.update(cx, |d, cx| d.set_value(text, window, cx));
        self.stop_on_failure = stop_on_failure;
        cx.notify();
    }

    pub fn start(&mut self, kind: &'static str, label: String, rows: Vec<Row>, skipped: usize, cx: &mut Context<Self>) {
        self.kind = kind;
        self.label = label;
        self.rows = rows;
        self.list.reset(self.rows.len());
        self.skipped = skipped;
        self.running = true;
        self.stopped = None;
        cx.notify();
    }

    pub fn set_row(&mut self, ix: usize, state: RowState, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get_mut(ix) {
            row.state = state;
            // A finished row may grow a line for its problem or note.
            self.list.splice(ix..ix + 1, 1);
            cx.notify();
        }
    }

    pub fn finish(&mut self, stopped: Option<String>, cx: &mut Context<Self>) {
        self.running = false;
        self.stopped = stopped;
        for row in &mut self.rows {
            if matches!(row.state, RowState::Running) {
                row.state = RowState::Pending;
            }
        }
        self.list.remeasure();
        cx.notify();
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (icon, color) = match &row.state {
            RowState::Pending => (Icon::new(IconName::Minus), muted),
            RowState::Running => (Icon::new(IconName::LoaderCircle), theme.primary),
            RowState::Done { passed: true, .. } => (Icon::new(IconName::CircleCheck), theme.success),
            RowState::Done { passed: false, .. } => (Icon::new(IconName::CircleX), theme.danger),
        };
        let name = if row.name.trim().is_empty() { "Untitled request".to_string() } else { row.name.clone() };
        let note = match &row.state {
            RowState::Done { result, .. } if result.problem().is_none() => result.note.clone(),
            _ => None,
        };
        let (detail, problem) = match &row.state {
            RowState::Done { result, .. } => {
                let mut parts = Vec::new();
                if let Some(status) = result.status {
                    parts.push(format!("{status} {}", result.status_text).trim().to_string());
                    parts.push(format!("{} ms", result.duration_ms));
                }
                let (passed, total) = result.checks();
                if total > 0 {
                    parts.push(format!("{passed}/{total} checks"));
                }
                (parts.join(" · "), result.problem())
            }
            RowState::Running => ("Sending…".to_string(), None),
            RowState::Pending => (String::new(), None),
        };
        let id = row.id.clone();
        v_flex()
            .id(("run-row", ix))
            .w_full()
            .px_3()
            .py_2()
            .gap_0p5()
            .border_b_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|s| s.bg(theme.list_hover))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(RunnerEvent::Open(id.clone()))))
            .child(
                h_flex()
                    .gap_2()
                    .child(icon.small().text_color(color))
                    .child(
                        div()
                            .w(px(44.))
                            .flex_none()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(row.badge.1)
                            .child(row.badge.0.clone()),
                    )
                    .child(div().flex_1().text_sm().truncate().child(name))
                    .child(div().text_xs().text_color(muted).child(detail)),
            )
            .when_some(problem, |el, problem| {
                el.child(div().pl(px(70.)).text_xs().text_color(theme.danger).truncate().child(problem))
            })
            .when_some(note, |el, note| {
                el.child(div().pl(px(70.)).text_xs().text_color(theme.warning).truncate().child(note))
            })
    }
}

impl Render for RunnerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (success, danger) = (theme.success, theme.danger);
        let done: Vec<bool> = self
            .rows
            .iter()
            .filter_map(|r| match &r.state {
                RowState::Done { passed, .. } => Some(*passed),
                _ => None,
            })
            .collect();
        let passed = done.iter().filter(|p| **p).count();
        let failed = done.len() - passed;
        let total = self.rows.len();
        let mut count = match total {
            1 => "1 request".to_string(),
            n => format!("{n} requests"),
        };
        if self.skipped > 0 {
            count.push_str(&format!(
                " · {} WebSocket request{} skipped",
                self.skipped,
                if self.skipped == 1 { "" } else { "s" }
            ));
        }
        let status = if self.running {
            format!("Running {} of {total}…", (done.len() + 1).min(total))
        } else if let Some(why) = &self.stopped {
            why.clone()
        } else if total == 0 {
            String::new()
        } else {
            "Finished.".to_string()
        };
        let rows = list(
            self.list.clone(),
            cx.processor(|this, ix: usize, _, cx| match this.rows.get(ix) {
                Some(row) => this.render_row(ix, row, cx).into_any_element(),
                None => div().into_any_element(),
            }),
        )
        .flex_1();
        let theme = cx.theme();
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .p_4()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .child(div().text_xs().text_color(muted).child(format!("Run {}", self.kind)))
                                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(self.label.clone()))
                                    .child(div().text_sm().text_color(muted).child(count)),
                            )
                            .child(if self.running {
                                Button::new("run-stop")
                                    .small()
                                    .icon(IconName::Square)
                                    .label("Stop")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RunnerEvent::Stop)))
                            } else {
                                Button::new("run-again")
                                    .small()
                                    .primary()
                                    .icon(IconName::Play)
                                    .label("Run again")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RunnerEvent::Run)))
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_4()
                            .text_sm()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child("Delay")
                                    .child(div().w(px(80.)).child(Input::new(&self.delay).small().id("run-delay")))
                                    .child(div().text_color(muted).child("ms between requests")),
                            )
                            .child(
                                Checkbox::new("run-stop-on-failure")
                                    .checked(self.stop_on_failure)
                                    .label("Stop at the first failure")
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.stop_on_failure = *checked;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .text_sm()
                            .child(div().text_color(success).child(format!("{passed} passed")))
                            .child(
                                div()
                                    .text_color(if failed > 0 { danger } else { muted })
                                    .child(format!("{failed} failed")),
                            )
                            .child(div().flex_1())
                            .child(div().text_color(muted).child(status)),
                    ),
            )
            .child(v_flex().flex_1().min_h_0().child(rows).when(total == 0, |el| {
                el.child(
                    div()
                        .p_4()
                        .text_sm()
                        .text_color(muted)
                        .child(format!("This {} has no requests to run.", self.kind.to_lowercase())),
                )
            }))
    }
}
