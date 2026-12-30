//! Recording calls through a local proxy: started from the Import menu,
//! shown at the bottom of the sidebar while it runs, with a dialog listing
//! what came through and a button that saves it as a collection.

use futures_util::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::record::Exchange;
use rust_i18n::t;

use super::Workbench;
use crate::net::InFlight;
use crate::record_proxy::Event;

/// The port the proxy tries first.
const FIRST_PORT: u16 = 8899;
/// How many calls one recording keeps.
const KEEP: usize = 1000;

pub(super) struct Recording {
    pub port: u16,
    task: InFlight,
    pub calls: Vec<Exchange>,
    /// The https hosts that went through unread, each once.
    pub tunnels: Vec<String>,
}

impl Workbench {
    pub(super) fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return self.show_recording(window, cx);
        }
        let (port, task, mut events) = match self.net.start_recorder(FIRST_PORT) {
            Ok(started) => started,
            Err(e) => return self.notify_error(e, window, cx),
        };
        self.recording = Some(Recording { port, task, calls: Vec::new(), tunnels: Vec::new() });
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let alive = this
                    .update(cx, |this, cx| {
                        let Some(r) = this.recording.as_mut().filter(|r| r.port == port) else { return };
                        match event {
                            Event::Call(call) if r.calls.len() < KEEP => r.calls.push(call),
                            Event::Call(_) => {}
                            Event::Tunnel(host) if !r.tunnels.contains(&host) => r.tunnels.push(host),
                            Event::Tunnel(_) => {}
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
        self.show_recording(window, cx);
        cx.notify();
    }

    pub(super) fn stop_recording(&mut self, cx: &mut Context<Self>) -> Option<Recording> {
        let r = self.recording.take()?;
        r.task.cancel();
        cx.notify();
        Some(r)
    }

    /// Stops and saves what was recorded as a new collection.
    fn save_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.stop_recording(cx) else { return };
        if r.calls.is_empty() {
            return;
        }
        let when = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M");
        let name = t!("record.collection_name", when = when.to_string()).into_owned();
        let (export, warnings) = reqlo_core::record::collection(&name, &r.calls);
        let count = match &export {
            reqlo_core::export::Export::Collection(c) => c.requests.len(),
            reqlo_core::export::Export::Workspace(_) => 0,
        };
        match self.store.import(export, &self.data.workspace.id) {
            Ok(_) => {
                self.reload(window, cx);
                let what = crate::i18n::plural("count.requests", count);
                window.push_notification(
                    Notification::success(t!("record.saved", name = name, what = what).into_owned()),
                    cx,
                );
                if !warnings.is_empty() {
                    super::notify_warnings(&warnings, window, cx);
                }
            }
            Err(e) => self.notify_error(t!("import.failed", error = e).into_owned(), window, cx),
        }
    }

    /// The sidebar's button while recording.
    pub(super) fn recording_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = self.recording.as_ref()?;
        Some(
            Button::new("open-recording")
                .ghost()
                .xsmall()
                .icon(IconName::Eye)
                .label(t!("record.badge", n = r.calls.len()).into_owned())
                .tooltip(t!("record.badge_hint", port = r.port).into_owned())
                .on_click(cx.listener(|this, _, window, cx| this.show_recording(window, cx)))
                .into_any_element(),
        )
    }

    pub(super) fn show_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(wb) = this.upgrade() else { return dialog };
            let Some(r) = wb.read(cx).recording.as_ref() else {
                return dialog.title(t!("record.title").into_owned()).child(
                    div()
                        .py_4()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t!("record.stopped").into_owned()),
                );
            };
            let proxy = format!("http://127.0.0.1:{}", r.port);
            let calls = r.calls.clone();
            let tunnels = r.tunnels.clone();
            let theme = cx.theme();
            let (muted, border, danger, success) = (theme.muted_foreground, theme.border, theme.danger, theme.success);

            let list = if calls.is_empty() {
                div().py_3().text_xs().text_color(muted).child(t!("record.empty").into_owned()).into_any_element()
            } else {
                let mut list = v_flex()
                    .id("record-calls")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .border_t_1()
                    .border_color(border)
                    .pt_1();
                for (ix, c) in calls.iter().enumerate().rev() {
                    let (status, color) = match c.status {
                        0 => ("—".to_string(), danger),
                        s => (s.to_string(), if s >= 400 { danger } else { success }),
                    };
                    list = list.child(
                        h_flex()
                            .id(SharedString::from(format!("record-call-{ix}")))
                            .gap_2()
                            .text_xs()
                            .child(div().w(px(32.)).flex_none().text_color(color).child(status))
                            .child(div().w(px(56.)).flex_none().child(c.method.clone()))
                            .child(div().flex_1().min_w_0().truncate().font_family("monospace").child(c.url.clone()))
                            .child(div().flex_none().text_color(muted).child(format!("{} ms", c.duration_ms))),
                    );
                }
                list.into_any_element()
            };
            let stop = {
                let wb = wb.downgrade();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = wb.update(cx, |wb, cx| wb.stop_recording(cx));
                    window.close_dialog(cx);
                }
            };
            let save = {
                let wb = wb.downgrade();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    let _ = wb.update(cx, |wb, cx| wb.save_recording(window, cx));
                }
            };
            let copy = {
                let proxy = proxy.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    cx.write_to_clipboard(ClipboardItem::new_string(proxy.clone()));
                }
            };
            dialog.title(t!("record.title").into_owned()).w(px(680.)).child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().font_family("monospace").text_sm().child(proxy.clone()))
                            .child(
                                Button::new("record-copy")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Copy)
                                    .tooltip(t!("record.copy").into_owned())
                                    .on_click(copy),
                            ),
                    )
                    .child(div().text_xs().text_color(muted).child(t!("record.hint", proxy = proxy).into_owned()))
                    .child(list)
                    .when(!tunnels.is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t!("record.tunnels", hosts = tunnels.join(", ")).into_owned()),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("record-stop")
                                    .outline()
                                    .small()
                                    .label(t!("record.stop").into_owned())
                                    .on_click(stop),
                            )
                            .child(
                                Button::new("record-save")
                                    .primary()
                                    .small()
                                    .label(t!("record.save", n = calls.len()).into_owned())
                                    .disabled(calls.is_empty())
                                    .on_click(save),
                            ),
                    ),
            )
        });
    }
}
