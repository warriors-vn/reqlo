//! A collection's mocks served on localhost, for another app to call: started
//! from the collection's menu, shown at the bottom of the sidebar while it
//! runs, with a dialog listing its routes and the requests it answered.

use std::collections::VecDeque;
use std::sync::{Arc, RwLock};

use futures_util::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::mock_server::{self, Route};
use rust_i18n::t;

use super::Workbench;
use crate::mock_server::{Hit, Routes};
use crate::net::InFlight;

/// The port a mock server tries first.
const FIRST_PORT: u16 = 4010;
/// How many answered requests the log keeps.
const LOG: usize = 200;

pub(super) struct Running {
    pub collection_id: String,
    pub port: u16,
    routes: Routes,
    task: InFlight,
    pub hits: VecDeque<Hit>,
}

impl Workbench {
    fn mock_routes(&self, collection_id: &str) -> Vec<Route> {
        mock_server::routes(self.data.requests.iter().filter(|r| r.collection_id.as_deref() == Some(collection_id)))
    }

    pub(super) fn mock_running(&self, collection_id: &str) -> bool {
        self.mock.as_ref().is_some_and(|m| m.collection_id == collection_id)
    }

    /// Keeps a running server's routes in step with the saved requests.
    pub(super) fn refresh_mock(&self) {
        let Some(m) = &self.mock else { return };
        let routes = self.mock_routes(&m.collection_id);
        if let Ok(mut live) = m.routes.write()
            && *live != routes
        {
            *live = routes;
        }
    }

    pub(super) fn toggle_mock(&mut self, collection_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.mock_running(&collection_id) {
            self.stop_mock(cx);
            return;
        }
        self.stop_mock(cx);
        let routes = self.mock_routes(&collection_id);
        if routes.is_empty() {
            return self.notify_error(t!("mock.no_mocks").into_owned(), window, cx);
        }
        let shared: Routes = Arc::new(RwLock::new(routes));
        let (port, task, mut hits) = match self.net.start_mock(FIRST_PORT, shared.clone()) {
            Ok(started) => started,
            Err(e) => return self.notify_error(e, window, cx),
        };
        self.mock =
            Some(Running { collection_id: collection_id.clone(), port, routes: shared, task, hits: VecDeque::new() });
        cx.spawn_in(window, async move |this, cx| {
            while let Some(hit) = hits.next().await {
                let alive = this
                    .update(cx, |this, cx| {
                        let Some(m) = this.mock.as_mut().filter(|m| m.port == port) else { return };
                        m.hits.push_front(hit);
                        m.hits.truncate(LOG);
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
        self.show_mock(window, cx);
        cx.notify();
    }

    pub(super) fn stop_mock(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.mock.take() {
            m.task.cancel();
            cx.notify();
        }
    }

    /// The sidebar's button while a server runs.
    pub(super) fn mock_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.mock.as_ref()?;
        Some(
            Button::new("open-mock")
                .ghost()
                .xsmall()
                .icon(IconName::Globe)
                .label(t!("mock.badge", port = m.port).into_owned())
                .tooltip(t!("mock.badge_hint").into_owned())
                .on_click(cx.listener(|this, _, window, cx| this.show_mock(window, cx)))
                .into_any_element(),
        )
    }

    pub(super) fn show_mock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(wb) = this.upgrade() else { return dialog };
            let workbench = wb.read(cx);
            let Some(m) = workbench.mock.as_ref() else {
                return dialog.title(t!("mock.title").into_owned()).child(
                    div()
                        .py_4()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t!("mock.stopped").into_owned()),
                );
            };
            let name = workbench
                .data
                .collections
                .iter()
                .find(|c| c.id == m.collection_id)
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let url = format!("http://127.0.0.1:{}", m.port);
            let routes = m.routes.read().map(|r| r.clone()).unwrap_or_default();
            let hits: Vec<Hit> = m.hits.iter().cloned().collect();
            let theme = cx.theme();
            let (muted, border, danger, success) = (theme.muted_foreground, theme.border, theme.danger, theme.success);

            let mut route_list = v_flex().id("mock-routes").max_h(px(200.)).overflow_y_scroll().gap_1();
            for (ix, r) in routes.iter().enumerate() {
                route_list = route_list.child(
                    h_flex()
                        .id(SharedString::from(format!("mock-route-{ix}")))
                        .gap_2()
                        .text_sm()
                        .child(
                            div()
                                .w(px(56.))
                                .flex_none()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(r.method.clone()),
                        )
                        .child(div().flex_1().min_w_0().truncate().font_family("monospace").child(r.path.clone()))
                        .child(div().flex_none().text_xs().text_color(muted).child(r.name.clone())),
                );
            }
            let log = if hits.is_empty() {
                div().py_3().text_xs().text_color(muted).child(t!("mock.no_hits").into_owned()).into_any_element()
            } else {
                let mut list = v_flex().id("mock-log").max_h(px(220.)).overflow_y_scroll().gap_0p5();
                for (ix, h) in hits.iter().enumerate() {
                    let color = if h.status >= 400 { danger } else { success };
                    list = list.child(
                        h_flex()
                            .id(SharedString::from(format!("mock-hit-{ix}")))
                            .gap_2()
                            .text_xs()
                            .child(div().w(px(64.)).flex_none().text_color(muted).child(clock(h.at)))
                            .child(div().w(px(32.)).flex_none().text_color(color).child(h.status.to_string()))
                            .child(div().w(px(56.)).flex_none().child(h.method.clone()))
                            .child(div().flex_1().min_w_0().truncate().font_family("monospace").child(h.target.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(muted)
                                    .child(h.route.clone().unwrap_or_else(|| t!("mock.miss").into_owned())),
                            ),
                    );
                }
                list.into_any_element()
            };
            let section = |label: String| {
                div()
                    .pt_1()
                    .pb_1()
                    .border_b_1()
                    .border_color(border)
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label)
            };
            let stop = {
                let wb = wb.downgrade();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = wb.update(cx, |wb, cx| wb.stop_mock(cx));
                    window.close_dialog(cx);
                }
            };
            let copy = {
                let url = url.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                }
            };
            dialog.title(t!("mock.title_of", name = name).into_owned()).w(px(640.)).child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().font_family("monospace").text_sm().child(url.clone()))
                            .child(
                                Button::new("mock-copy")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Copy)
                                    .tooltip(t!("mock.copy_url").into_owned())
                                    .on_click(copy),
                            )
                            .child(
                                Button::new("mock-stop")
                                    .outline()
                                    .small()
                                    .label(t!("mock.stop").into_owned())
                                    .on_click(stop),
                            ),
                    )
                    .child(div().text_xs().text_color(muted).child(t!("mock.hint").into_owned()))
                    .child(section(crate::i18n::plural("count.routes", routes.len())))
                    .child(route_list)
                    .child(section(t!("mock.log").into_owned()))
                    .child(log),
            )
        });
    }
}

/// The local time of day a request came in.
fn clock(at: i64) -> String {
    jiff::Timestamp::from_millisecond(at)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string())
        .unwrap_or_default()
}
