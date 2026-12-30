//! A simple load test: one request sent many times, some at once, with
//! latency percentiles, throughput, errors and a histogram as it runs.

use std::time::Instant;

use futures_util::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::load::{self, Sample};
use reqlo_core::model::{ApiRequest, Protocol};
use reqlo_core::{Prepared, resolve};
use rust_i18n::t;

use super::{Main, Workbench};
use crate::net::LoadRun;
use crate::theme::status_color;

const MAX_REQUESTS: usize = 100_000;
const MAX_CONCURRENCY: usize = 500;
const BUCKETS: usize = 24;

pub(super) enum LoadEvent {
    Start { total: usize, concurrency: usize },
}

pub(super) struct LoadTest {
    label: String,
    prepared: Prepared,
    total: Entity<InputState>,
    concurrency: Entity<InputState>,
    run: Option<LoadRun>,
    samples: Vec<Sample>,
    target: usize,
    started: Option<Instant>,
    wall_ms: f64,
    generation: u64,
}

impl EventEmitter<LoadEvent> for LoadTest {}

pub(super) fn format_ms(ms: f64) -> String {
    if ms >= 1000.0 { format!("{:.2} s", ms / 1000.0) } else { format!("{ms:.1} ms") }
}

impl LoadTest {
    fn new(label: String, prepared: Prepared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let total = cx.new(|cx| InputState::new(window, cx).placeholder("100").default_value("100"));
        let concurrency = cx.new(|cx| InputState::new(window, cx).placeholder("10").default_value("10"));
        Self {
            label,
            prepared,
            total,
            concurrency,
            run: None,
            samples: Vec::new(),
            target: 0,
            started: None,
            wall_ms: 0.0,
            generation: 0,
        }
    }

    fn running(&self) -> bool {
        self.run.is_some()
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.running() {
            self.stop(cx);
            return;
        }
        let total = load::parse_count(&self.total.read(cx).value(), 100, MAX_REQUESTS);
        let concurrency = load::parse_count(&self.concurrency.read(cx).value(), 10, MAX_CONCURRENCY);
        cx.emit(LoadEvent::Start { total, concurrency });
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.run = None;
        if let Some(started) = self.started {
            self.wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        }
        cx.notify();
    }

    fn attach(
        &mut self,
        run: LoadRun,
        mut samples: futures_channel::mpsc::UnboundedReceiver<Sample>,
        total: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        self.run = Some(run);
        self.samples.clear();
        self.target = total;
        self.started = Some(Instant::now());
        self.wall_ms = 0.0;
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = samples.next().await {
                // Takes whatever else has arrived, to redraw once per batch.
                let mut batch = vec![first];
                while let Ok(s) = samples.try_recv() {
                    batch.push(s);
                }
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.generation != generation || this.run.is_none() {
                            return false;
                        }
                        this.samples.extend(batch);
                        if let Some(started) = this.started {
                            this.wall_ms = started.elapsed().as_secs_f64() * 1000.0;
                        }
                        if this.samples.len() >= this.target {
                            this.run = None;
                        }
                        cx.notify();
                        this.run.is_some()
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
            }
        })
        .detach();
        cx.notify();
    }
}

fn tile(label: String, value: String, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .min_w(px(96.))
        .gap_0p5()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .child(div().text_xs().text_color(theme.muted_foreground).child(label))
        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(value))
}

impl Render for LoadTest {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sum = load::summarize(&self.samples, self.wall_ms, BUCKETS);
        let running = self.running();
        let theme = cx.theme();
        let (muted, border, accent) = (theme.muted_foreground, theme.border, theme.primary);
        let field = |label: String, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(label))
                .child(div().w(px(110.)).child(Input::new(input).small().disabled(running)))
        };
        let controls = h_flex()
            .gap_3()
            .items_end()
            .child(field(t!("load.requests").into_owned(), &self.total))
            .child(field(t!("load.concurrency").into_owned(), &self.concurrency))
            .child(div().flex_1())
            .child(
                Button::new("load-toggle")
                    .small()
                    .when(running, |b| b.outline())
                    .when(!running, |b| b.primary())
                    .label(if running { t!("load.stop") } else { t!("load.start") }.into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            );
        let done = sum.count;
        let fraction = if self.target > 0 { done as f32 / self.target as f32 } else { 0.0 };
        let progress = (self.target > 0).then(|| {
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("load.progress", done = done, total = self.target).into_owned())
                        .child(div().flex_1())
                        .child(format_ms(self.wall_ms)),
                )
                .child(
                    div()
                        .h(px(6.))
                        .w_full()
                        .rounded_full()
                        .bg(border)
                        .child(div().h_full().rounded_full().bg(accent).w(relative(fraction.min(1.0)))),
                )
        });
        let stats = (done > 0).then(|| {
            let failed_color = if sum.failed > 0 { theme.danger } else { theme.foreground };
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(tile(t!("load.rps").into_owned(), format!("{:.1}", sum.rps), cx))
                        .child(tile("p50".into(), format_ms(sum.p50), cx))
                        .child(tile("p95".into(), format_ms(sum.p95), cx))
                        .child(tile("p99".into(), format_ms(sum.p99), cx))
                        .child(
                            tile(t!("load.failed").into_owned(), sum.failed.to_string(), cx).text_color(failed_color),
                        ),
                )
                .child(
                    div().text_xs().text_color(muted).child(
                        t!(
                            "load.spread",
                            min = format_ms(sum.min),
                            mean = format_ms(sum.mean),
                            max = format_ms(sum.max)
                        )
                        .into_owned(),
                    ),
                )
        });
        let outcomes = (done > 0).then(|| {
            h_flex().gap_1p5().flex_wrap().children(sum.outcomes.iter().take(8).map(|(key, n)| {
                let color = key.parse::<u16>().map_or(theme.danger, |code| status_color(code, cx));
                h_flex()
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .text_xs()
                    .child(div().max_w(px(360.)).truncate().text_color(color).child(key.clone()))
                    .child(div().text_color(muted).child(format!("× {n}")))
            }))
        });
        let peak = sum.buckets.iter().map(|b| b.1).max().unwrap_or(0).max(1);
        let histogram = (done > 1).then(|| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(t!("load.histogram").into_owned()))
                .child(h_flex().h(px(90.)).items_end().gap(px(2.)).children(sum.buckets.iter().map(|(upper, n)| {
                    let h = (*n as f32 / peak as f32 * 90.0).max(if *n > 0 { 2.0 } else { 0.0 });
                    div()
                        .id(SharedString::from(format!("load-bar-{upper}")))
                        .flex_1()
                        .h(px(h))
                        .rounded_t_sm()
                        .bg(accent.opacity(0.75))
                        .tooltip({
                            let text = format!("≤ {}: {n}", format_ms(*upper));
                            move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
                        })
                })))
                .child(h_flex().text_xs().text_color(muted).child(format_ms(sum.min)).child(div().flex_1()).child(
                    if sum.max > sum.p99 {
                        t!("load.tail", p99 = format_ms(sum.p99), max = format_ms(sum.max)).into_owned()
                    } else {
                        format_ms(sum.max)
                    },
                ))
        });
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .font_family(theme.mono_font_family.clone())
                    .truncate()
                    .child(self.label.clone()),
            )
            .child(div().text_xs().text_color(muted).child(t!("load.note").into_owned()))
            .child(controls)
            .children(progress)
            .children(stats)
            .children(outcomes)
            .children(histogram)
    }
}

impl Workbench {
    /// Opens the load test for a saved HTTP request.
    pub(super) fn open_load_test(&mut self, target: Main, window: &mut Window, cx: &mut Context<Self>) {
        let Main::Request(id) = target else { return };
        let request: ApiRequest = if self.main == Main::Request(id.clone()) {
            self.editor.update(cx, |e, cx| e.collect(cx))
        } else {
            match self.data.requests.iter().find(|r| r.id == id) {
                Some(r) => r.clone(),
                None => return,
            }
        };
        if request.protocol != Protocol::Http {
            window.push_notification(Notification::warning(t!("load.http_only").into_owned()), cx);
            return;
        }
        let ancestors = self.ancestors_of(&request);
        let vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
        let prepared = match self.prepare_send(&request, &ancestors, &vars, Vec::new()) {
            Ok(p) => p,
            Err(e) => return self.notify_error(e, window, cx),
        };
        let label = format!("{} {}", prepared.method.as_str(), prepared.url);
        let view = cx.new(|cx| LoadTest::new(label, prepared, window, cx));
        cx.subscribe_in(&view, window, |this, view, event: &LoadEvent, window, cx| match event {
            LoadEvent::Start { total, concurrency } => {
                let prepared = view.read(cx).prepared.clone();
                let (run, samples) = this.net.load(prepared, *total, *concurrency);
                view.update(cx, |v, cx| v.attach(run, samples, *total, window, cx));
            }
        })
        .detach();
        let title = t!("load.title", name = request.name).into_owned();
        window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(720.)).child(view.clone()));
    }
}
