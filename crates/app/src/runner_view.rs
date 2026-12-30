//! The collection runner: every request under a collection or folder, sent
//! one after another, each with what its checks made of the response.

use rust_i18n::t;

use crate::i18n::plural;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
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
    /// Save the run's results as a report.
    Export(Report),
    /// Show this kept run.
    ShowPast(String),
    /// Run the target shown every so many minutes, or stop doing so.
    Schedule(Option<u32>),
}

/// The periods a run can repeat at, in minutes.
const SCHEDULES: [u32; 6] = [1, 5, 15, 30, 60, 180];

#[derive(Clone, Copy)]
pub enum Report {
    Json,
    Junit,
    Html,
}

#[derive(Clone)]
pub enum RowState {
    Pending,
    Running,
    Done { result: runner::Result, passed: bool },
}

pub struct Row {
    pub id: String,
    /// The data file's row this send used, counted from 1.
    pub iteration: Option<usize>,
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
    /// How many times to run without a data file.
    repeat: Entity<InputState>,
    retries: Entity<InputState>,
    stop_on_failure: bool,
    /// A data file's name and rows: the run goes through its requests once per row.
    data: Option<(String, Vec<runner::Iteration>)>,
    data_error: Option<String>,
    /// Iterations in the run going on or last run; 0 for a single plain pass.
    iterations: usize,
    /// When the run shown ended, for one brought back from the kept runs.
    finished_at: Option<reqlo_core::model::Millis>,
    /// The kept runs, newest first.
    past: Vec<reqlo_store::RunSummary>,
    /// Each row's change from the run before, and when that one ended.
    changes: Vec<Option<runner::Change>>,
    compared_with: Option<reqlo_core::model::Millis>,
    /// How often the target shown runs by itself, in minutes.
    schedule: Option<u32>,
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
            repeat: cx.new(|cx| InputState::new(window, cx).placeholder("1")),
            retries: cx.new(|cx| InputState::new(window, cx).placeholder("0")),
            stop_on_failure: false,
            data: None,
            data_error: None,
            iterations: 0,
            finished_at: None,
            past: Vec::new(),
            changes: Vec::new(),
            compared_with: None,
            schedule: None,
        }
    }

    pub fn set_schedule(&mut self, minutes: Option<u32>, cx: &mut Context<Self>) {
        if self.schedule != minutes {
            self.schedule = minutes;
            cx.notify();
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// How the run shown went against the one before it of the same target.
    pub fn set_comparison(
        &mut self,
        changes: Vec<Option<runner::Change>>,
        at: reqlo_core::model::Millis,
        cx: &mut Context<Self>,
    ) {
        self.changes = changes;
        self.compared_with = Some(at);
        self.list.remeasure();
        cx.notify();
    }

    /// Forgets the run shown, as for another workspace.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.label.clear();
        self.rows.clear();
        self.list.reset(0);
        self.running = false;
        self.stopped = None;
        self.finished_at = None;
        self.changes.clear();
        self.compared_with = None;
        cx.notify();
    }

    pub fn set_past(&mut self, past: Vec<reqlo_store::RunSummary>, cx: &mut Context<Self>) {
        self.past = past;
        cx.notify();
    }

    /// The run shown, to keep: None while it runs or when nothing finished.
    pub fn record(&self, workspace_id: &str, target_id: &str) -> Option<runner::Record> {
        if self.running || !self.rows.iter().any(|r| matches!(r.state, RowState::Done { .. })) {
            return None;
        }
        Some(runner::Record {
            id: reqlo_core::model::new_id(),
            workspace_id: workspace_id.to_string(),
            kind: self.kind.to_string(),
            target_id: target_id.to_string(),
            label: self.label.clone(),
            finished_at: reqlo_core::model::now_ms(),
            iterations: self.iterations,
            skipped: self.skipped,
            stopped: self.stopped.clone(),
            rows: self
                .rows
                .iter()
                .map(|row| {
                    let (result, passed) = match &row.state {
                        RowState::Done { result, passed } => (Some(result.clone()), *passed),
                        _ => (None, false),
                    };
                    runner::RecordRow {
                        request_id: row.id.clone(),
                        name: row.name.clone(),
                        method: row.badge.0.to_string(),
                        iteration: row.iteration,
                        result,
                        passed,
                    }
                })
                .collect(),
        })
    }

    /// Shows a kept run as it ended.
    pub fn show_record(&mut self, record: runner::Record, cx: &mut Context<Self>) {
        self.kind = if record.kind == "Folder" { "Folder" } else { "Collection" };
        self.label = record.label;
        self.iterations = record.iterations;
        self.skipped = record.skipped;
        self.stopped = record.stopped;
        self.running = false;
        self.finished_at = Some(record.finished_at);
        self.changes.clear();
        self.compared_with = None;
        self.rows = record
            .rows
            .into_iter()
            .map(|row| {
                let color = match reqlo_core::model::HttpMethod::parse(&row.method) {
                    Some(method) => crate::theme::method_color(method, cx),
                    None => cx.theme().cyan,
                };
                Row {
                    id: row.request_id,
                    iteration: row.iteration,
                    name: row.name,
                    badge: (row.method.into(), color),
                    state: match row.result {
                        Some(result) => RowState::Done { result, passed: row.passed },
                        None => RowState::Pending,
                    },
                }
            })
            .collect();
        self.list.reset(self.rows.len());
        cx.notify();
    }

    /// The passes to make: the data file's rows when one is chosen, else
    /// as many empty ones as asked for; `None` for a single plain pass.
    pub fn iterations(&self, cx: &App) -> Option<Vec<runner::Iteration>> {
        if let Some((_, rows)) = &self.data {
            return Some(rows.clone());
        }
        match runner::parse_iterations(&self.repeat.read(cx).value()) {
            1 => None,
            n => Some(vec![Vec::new(); n]),
        }
    }

    fn pick_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = crate::files::pick(false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = picked.await.and_then(|p| p.into_iter().next()) else { return };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let read = cx
                .background_spawn(async move {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| t!("notice.read_failed", path = name, error = e).into_owned())?;
                    runner::parse_data(&name, &text).map(|rows| (name, rows))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(data) => {
                        this.data = Some(data);
                        this.data_error = None;
                    }
                    Err(e) => this.data_error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn has_run(&self) -> bool {
        !self.label.is_empty()
    }

    /// The pause between requests in milliseconds, whether to stop at the
    /// first failure, how many times to run without a data file, and how
    /// many times to send a flaky failure again.
    pub fn options(&self, cx: &App) -> (u64, bool, usize, u32) {
        (
            runner::parse_delay(&self.delay.read(cx).value()),
            self.stop_on_failure,
            runner::parse_iterations(&self.repeat.read(cx).value()),
            runner::parse_retries(&self.retries.read(cx).value()),
        )
    }

    pub fn set_options(
        &mut self,
        (delay, stop_on_failure, repeat, retries): (u64, bool, usize, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = if delay == 0 { String::new() } else { delay.to_string() };
        self.delay.update(cx, |d, cx| d.set_value(text, window, cx));
        let text = if repeat <= 1 { String::new() } else { repeat.to_string() };
        self.repeat.update(cx, |d, cx| d.set_value(text, window, cx));
        let text = if retries == 0 { String::new() } else { retries.to_string() };
        self.retries.update(cx, |d, cx| d.set_value(text, window, cx));
        self.stop_on_failure = stop_on_failure;
        cx.notify();
    }

    pub fn start(
        &mut self,
        kind: &'static str,
        label: String,
        rows: Vec<Row>,
        skipped: usize,
        iterations: usize,
        cx: &mut Context<Self>,
    ) {
        self.kind = kind;
        self.iterations = iterations;
        self.label = label;
        self.rows = rows;
        self.list.reset(self.rows.len());
        self.skipped = skipped;
        self.running = true;
        self.stopped = None;
        self.finished_at = None;
        self.changes.clear();
        self.compared_with = None;
        cx.notify();
    }

    /// The run's results as a report, with a file name for it.
    pub fn report(&self, format: Report) -> (String, String) {
        let entries: Vec<runner::Entry> = self
            .rows
            .iter()
            .map(|row| runner::Entry {
                name: &row.name,
                method: &row.badge.0,
                iteration: row.iteration,
                outcome: match &row.state {
                    RowState::Done { result, passed } => Some((result, *passed)),
                    _ => None,
                },
            })
            .collect();
        let stem: String =
            self.label.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
        let stem = stem.trim_matches('-');
        let stem = if stem.is_empty() { "run" } else { stem };
        match format {
            Report::Json => (format!("{stem}-run.json"), runner::report_json(&self.label, &entries)),
            Report::Junit => (format!("{stem}-junit.xml"), runner::report_junit(&self.label, &entries)),
            Report::Html => (
                format!("{stem}-report.html"),
                reqlo_core::run_html::report_html(&self.label, reqlo_core::model::now_ms(), &entries),
            ),
        }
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
        let name = if row.name.trim().is_empty() { t!("sidebar.untitled").into_owned() } else { row.name.clone() };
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
                    parts.push(t!("runner2.checks", passed = passed, total = total).into_owned());
                }
                (parts.join(" · "), result.problem())
            }
            RowState::Running => (t!("response.sending").into_owned(), None),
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
                    .when_some(row.iteration, |el, n| {
                        el.child(div().w(px(32.)).flex_none().text_xs().text_color(muted).child(format!("#{n}")))
                    })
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
                    .when_some(self.changes.get(ix).copied().flatten(), |el, change| {
                        let (text, color) = match change {
                            runner::Change::Broke => (t!("runner2.newly_failing").into_owned(), theme.danger),
                            runner::Change::Fixed => (t!("runner2.fixed_badge").into_owned(), theme.success),
                        };
                        el.child(
                            div()
                                .px_1p5()
                                .rounded_sm()
                                .border_1()
                                .border_color(color)
                                .text_xs()
                                .text_color(color)
                                .child(text),
                        )
                    })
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

impl RunnerView {
    /// The data file: none, or its name and rows, with a way to change it.
    fn render_data(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let label = match &self.data {
            Some((name, rows)) => {
                format!("{name} · {}", plural("runner.iteration_count", rows.len()))
            }
            None => t!("runner.choose_data").into_owned(),
        };
        h_flex()
            .gap_2()
            .text_sm()
            .child(t!("runner.data").into_owned())
            .child(
                Button::new("run-data")
                    .small()
                    .outline()
                    .icon(IconName::File)
                    .label(label)
                    .on_click(cx.listener(|this, _, window, cx| this.pick_data(window, cx))),
            )
            .when(self.data.is_some(), |el| {
                el.child(
                    Button::new("run-data-clear")
                        .small()
                        .ghost()
                        .icon(IconName::Close)
                        .tooltip(t!("runner.no_data").into_owned())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.data = None;
                            cx.notify();
                        })),
                )
            })
            .child(div().text_color(muted).child(if self.data.is_some() {
                t!("runner2.data_on").into_owned()
            } else {
                t!("runner2.data_off").into_owned()
            }))
            .when_some(self.data_error.clone(), |el, e| el.child(div().text_color(danger).truncate().child(e)))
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
        let mut count = if let Some(each) = total.checked_div(self.iterations) {
            format!("{} × {}", plural("sidebar.found", each), plural("runner.iteration_count", self.iterations))
        } else {
            plural("sidebar.found", total)
        };
        if self.skipped > 0 {
            count.push_str(" · ");
            count.push_str(&plural("runner.skipped", self.skipped));
        }
        let status = if self.running {
            t!("runner.running", n = (done.len() + 1).min(total), total = total).into_owned()
        } else if let Some(why) = &self.stopped {
            why.clone()
        } else if total == 0 {
            String::new()
        } else if let Some(at) = self.finished_at {
            t!("runner.finished_at", at = crate::history_view::local_time(at)).into_owned()
        } else {
            t!("runner.finished").into_owned()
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
                                    .child(
                                        div().text_xs().text_color(muted).child(
                                            if self.kind == "Folder" {
                                                t!("runner.run_folder")
                                            } else {
                                                t!("runner.run_collection")
                                            }
                                            .into_owned(),
                                        ),
                                    )
                                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(self.label.clone()))
                                    .child(div().text_sm().text_color(muted).child(count)),
                            )
                            .when(!self.label.is_empty(), |el| {
                                let view = cx.entity().downgrade();
                                let current = self.schedule;
                                let label = match current {
                                    Some(m) => every(m),
                                    None => t!("runner.schedule").into_owned(),
                                };
                                let button = Button::new("run-schedule")
                                    .small()
                                    .ghost()
                                    .icon(IconName::Calendar)
                                    .label(label)
                                    .tooltip(t!("runner.schedule_hint").into_owned());
                                let button = if current.is_some() { button.selected(true) } else { button };
                                el.child(button.dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                                    let item = |label: String, minutes: Option<u32>| {
                                        let view = view.clone();
                                        PopupMenuItem::new(label).checked(current == minutes).on_click(
                                            move |_, _, cx| {
                                                let _ =
                                                    view.update(cx, |_, cx| cx.emit(RunnerEvent::Schedule(minutes)));
                                            },
                                        )
                                    };
                                    menu = menu.item(item(t!("runner.schedule_off").into_owned(), None));
                                    for m in SCHEDULES {
                                        menu = menu.item(item(every(m), Some(m)));
                                    }
                                    menu
                                }))
                            })
                            .when(!self.running && !self.past.is_empty(), |el| {
                                let view = cx.entity().downgrade();
                                let past = self.past.clone();
                                el.child(
                                    Button::new("run-past")
                                        .small()
                                        .ghost()
                                        .icon(IconName::Inbox)
                                        .label(t!("runner.past").into_owned())
                                        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                                            let now = reqlo_core::model::now_ms();
                                            for run in &past {
                                                let view = view.clone();
                                                let id = run.id.clone();
                                                let label = format!(
                                                    "{} · {} · {}",
                                                    run.label,
                                                    t!("runner2.past", passed = run.passed, failed = run.failed),
                                                    crate::i18n::ago(run.finished_at, now)
                                                );
                                                menu =
                                                    menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                                        let _ = view.update(cx, |_, cx| {
                                                            cx.emit(RunnerEvent::ShowPast(id.clone()))
                                                        });
                                                    }));
                                            }
                                            menu
                                        }),
                                )
                            })
                            .when(!self.running && !done.is_empty(), |el| {
                                let view = cx.entity().downgrade();
                                el.child(
                                    Button::new("run-export")
                                        .small()
                                        .outline()
                                        .icon(IconName::ArrowDown)
                                        .label(t!("common.export").into_owned())
                                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                            let item = |label: &'static str, format: Report| {
                                                let view = view.clone();
                                                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                                    let _ =
                                                        view.update(cx, |_, cx| cx.emit(RunnerEvent::Export(format)));
                                                })
                                            };
                                            menu.item(item("JSON report", Report::Json))
                                                .item(item("JUnit XML (for CI)", Report::Junit))
                                                .item(item("HTML report", Report::Html))
                                        }),
                                )
                            })
                            .child(if self.running {
                                Button::new("run-stop")
                                    .small()
                                    .icon(IconName::Square)
                                    .label(t!("runner.stop").into_owned())
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RunnerEvent::Stop)))
                            } else {
                                Button::new("run-again")
                                    .small()
                                    .primary()
                                    .icon(IconName::Play)
                                    .label(t!("runner.again").into_owned())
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
                                    .child(t!("runner.delay").into_owned())
                                    .child(div().w(px(80.)).child(Input::new(&self.delay).small().id("run-delay")))
                                    .child(div().text_color(muted).child(t!("runner.between").into_owned())),
                            )
                            .when(self.data.is_none(), |el| {
                                el.child(h_flex().gap_2().child(t!("runner.iterations").into_owned()).child(
                                    div().w(px(64.)).child(Input::new(&self.repeat).small().id("run-iterations")),
                                ))
                            })
                            .child(
                                h_flex()
                                    .id("run-retries-label")
                                    .gap_2()
                                    .child(t!("runner.retries").into_owned())
                                    .child(div().w(px(56.)).child(Input::new(&self.retries).small().id("run-retries")))
                                    .tooltip(|window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(
                                            t!("runner.retries_hint").into_owned(),
                                        )
                                        .build(window, cx)
                                    }),
                            )
                            .child(
                                Checkbox::new("run-stop-on-failure")
                                    .checked(self.stop_on_failure)
                                    .label(t!("runner.stop_on_failure").into_owned())
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.stop_on_failure = *checked;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(self.render_data(cx))
                    .child(
                        h_flex()
                            .gap_3()
                            .text_sm()
                            .child(div().text_color(success).child(t!("runner.passed", n = passed).into_owned()))
                            .child(
                                div()
                                    .text_color(if failed > 0 { danger } else { muted })
                                    .child(t!("runner.failed", n = failed).into_owned()),
                            )
                            .when_some(self.compared_with, |el, at| {
                                let broke = self.changes.iter().filter(|c| **c == Some(runner::Change::Broke)).count();
                                let fixed = self.changes.iter().filter(|c| **c == Some(runner::Change::Fixed)).count();
                                let when = crate::i18n::ago(at, reqlo_core::model::now_ms());
                                let mut parts = Vec::new();
                                if broke > 0 {
                                    parts.push(t!("runner.broke", n = broke).into_owned());
                                }
                                if fixed > 0 {
                                    parts.push(t!("runner.fixed", n = fixed).into_owned());
                                }
                                let text = match parts.is_empty() {
                                    true => t!("runner.no_change", when = when).into_owned(),
                                    false => t!("runner.changed", parts = parts.join(", "), when = when).into_owned(),
                                };
                                el.child(div().text_color(if broke > 0 { danger } else { muted }).child(text))
                            })
                            .child(div().flex_1())
                            .child(div().text_color(muted).child(status)),
                    ),
            )
            .child(v_flex().flex_1().min_h_0().child(rows).when(total == 0, |el| {
                el.child(
                    div().p_4().text_sm().text_color(muted).child(
                        if self.kind == "Folder" { t!("runner.empty_folder") } else { t!("runner.empty_collection") }
                            .into_owned(),
                    ),
                )
            }))
    }
}

/// "Every 15 minutes", "Every hour", "Every 3 hours".
fn every(minutes: u32) -> String {
    if minutes % 60 == 0 {
        crate::i18n::plural("runner.every_hours", (minutes / 60) as usize)
    } else {
        crate::i18n::plural("runner.every_minutes", minutes as usize)
    }
}
