//! The workspace's cookie jar: saved after each response, swapped with the
//! workspace, and a dialog to look through it and delete from it.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::cookies::{Cookie, Jar};
use reqlo_core::now_ms;
use rust_i18n::t;

use super::Workbench;

fn setting_key(workspace_id: &str) -> String {
    format!("cookies:{workspace_id}")
}

/// A workspace's saved cookies.
pub(crate) fn saved(store: &reqlo_store::Store, workspace_id: &str) -> Jar {
    store
        .setting(&setting_key(workspace_id))
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<Jar>(&text).ok())
        .unwrap_or_default()
}

impl Workbench {
    /// Puts the open workspace's saved cookies in the jar the client uses.
    pub(super) fn load_cookies(&self) {
        let id = &self.data.workspace.id;
        self.net.cookies.load(id, saved(&self.store, id));
    }

    /// Saves the jar if a response (or the dialog) changed it.
    pub(super) fn keep_cookies(&self) {
        let Some((workspace_id, jar)) = self.net.cookies.take_changed() else { return };
        let text = (!jar.cookies.is_empty()).then(|| serde_json::to_string(&jar).unwrap_or_default());
        if let Err(e) = self.store.set_setting(&setting_key(&workspace_id), text.as_deref()) {
            eprintln!("reqlo: cookies not saved: {e}");
        }
    }

    fn change_cookies(&mut self, change: impl FnOnce(&mut Jar), cx: &mut Context<Self>) {
        self.net.cookies.update(change);
        self.keep_cookies();
        cx.notify();
    }

    pub(super) fn show_cookies(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(wb) = this.upgrade() else { return dialog };
            let mut jar = wb.read(cx).net.cookies.jar();
            jar.purge(now_ms());
            let theme = cx.theme();
            let (muted, border) = (theme.muted_foreground, theme.border);
            let on_change = |change: Box<dyn Fn(&mut Jar)>| {
                let wb = wb.downgrade();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = wb.update(cx, |wb, cx| wb.change_cookies(|jar| change(jar), cx));
                }
            };

            let body = if jar.cookies.is_empty() {
                div()
                    .py_6()
                    .text_sm()
                    .text_color(muted)
                    .text_center()
                    .child(t!("cookies.empty").into_owned())
                    .into_any_element()
            } else {
                let mut list = v_flex().id("cookie-list").max_h(px(420.)).overflow_y_scroll().gap_3();
                for domain in jar.domains() {
                    let mut cookies: Vec<&Cookie> = jar.cookies.iter().filter(|c| c.domain == domain).collect();
                    cookies.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
                    let mut group = v_flex().child(
                        h_flex()
                            .justify_between()
                            .pb_1()
                            .border_b_1()
                            .border_color(border)
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(domain.clone()))
                            .child(
                                Button::new(SharedString::from(format!("forget-{domain}")))
                                    .ghost()
                                    .xsmall()
                                    .label(t!("cookies.delete_all").into_owned())
                                    .on_click(on_change(Box::new({
                                        let domain = domain.clone();
                                        move |jar| jar.remove_domain(&domain)
                                    }))),
                            ),
                    );
                    for (ix, cookie) in cookies.into_iter().enumerate() {
                        group = group.child(cookie_row(
                            cookie,
                            &domain,
                            ix,
                            muted,
                            on_change(Box::new({
                                let (name, domain, path) =
                                    (cookie.name.clone(), cookie.domain.clone(), cookie.path.clone());
                                move |jar| jar.remove(&name, &domain, &path)
                            })),
                        ));
                    }
                    list = list.child(group);
                }
                list.into_any_element()
            };

            let count = jar.cookies.len();
            dialog.title(t!("sidebar.cookies").into_owned()).w(px(620.)).child(
                v_flex()
                    .gap_3()
                    .child(div().text_xs().text_color(muted).child(
                        "Kept for this workspace from the responses' Set-Cookie headers, and sent back to the \
                             same site. A request that sets its own Cookie header sends that one instead.",
                    ))
                    .child(body)
                    .when(count > 0, |el| {
                        el.child(
                            h_flex().justify_end().child(
                                Button::new("clear-cookies")
                                    .outline()
                                    .small()
                                    .label(if count == 1 {
                                        t!("cookies.delete_one").into_owned().to_owned()
                                    } else {
                                        t!("cookies.delete_n", n = count).into_owned()
                                    })
                                    .on_click(on_change(Box::new(|jar| jar.cookies.clear()))),
                            ),
                        )
                    }),
            )
        });
    }
}

fn cookie_row(
    cookie: &Cookie,
    domain: &str,
    ix: usize,
    muted: Hsla,
    on_delete: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut facts = vec![format!("Path {}", cookie.path)];
    facts.push(match cookie.expires {
        Some(at) => format!("expires {}", expiry(at)),
        None => "kept until deleted".to_owned(),
    });
    if !cookie.host_only {
        facts.push("subdomains too".to_owned());
    }
    if cookie.secure {
        facts.push(t!("cookies.https_only").into_owned().to_owned());
    }
    if cookie.http_only {
        facts.push("HttpOnly".to_owned());
    }
    h_flex()
        .gap_2()
        .py_1()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(cookie.name.clone()))
                        .child(div().min_w_0().truncate().text_color(muted).child(cookie.value.clone())),
                )
                .child(div().text_xs().text_color(muted).child(facts.join(" · "))),
        )
        .child(
            Button::new(SharedString::from(format!("forget-{domain}-{ix}")))
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip(t!("cookies.delete").into_owned())
                .on_click(on_delete),
        )
}

/// When a cookie runs out, in the local time zone.
fn expiry(at: i64) -> String {
    jiff::Timestamp::from_millisecond(at)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|_| "later".to_owned())
}
