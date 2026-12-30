//! The workspace's cookie jar: saved after each response, swapped with the
//! workspace, and a dialog to look through it and delete from it.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::cookies::{Cookie, Draft, DraftError, Jar};
use reqlo_core::now_ms;
use rust_i18n::t;

use super::Workbench;
use crate::assets::Ph;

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

    /// Opens the form for a new cookie, or to change `cookie`.
    pub(super) fn edit_cookie(&mut self, cookie: Option<Cookie>, window: &mut Window, cx: &mut Context<Self>) {
        let editing = cookie.is_some();
        let form = cx.new(|cx| CookieForm::new(cookie, window, cx));
        cx.subscribe_in(&form, window, move |this, _, saved: &Saved, window, cx| {
            let (cookie, original) = (saved.cookie.clone(), saved.original.clone());
            this.change_cookies(
                |jar| jar.put(cookie, original.as_ref().map(|(n, d, p)| (n.as_str(), d.as_str(), p.as_str()))),
                cx,
            );
            window.close_dialog(cx);
        })
        .detach();
        let title = if editing { t!("cookies.edit") } else { t!("cookies.add") }.into_owned();
        window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(520.)).child(form.clone()));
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
                        let on_edit = {
                            let (wb, cookie) = (wb.downgrade(), cookie.clone());
                            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                let _ = wb.update(cx, |wb, cx| wb.edit_cookie(Some(cookie.clone()), window, cx));
                            }
                        };
                        group = group.child(cookie_row(
                            cookie,
                            &domain,
                            ix,
                            muted,
                            on_edit,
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
                    .child(div().text_xs().text_color(muted).child(t!("cookies.about").into_owned()))
                    .child(body)
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("add-cookie")
                                    .outline()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label(t!("cookies.add").into_owned())
                                    .on_click({
                                        let wb = wb.downgrade();
                                        move |_, window, cx| {
                                            let _ = wb.update(cx, |wb, cx| wb.edit_cookie(None, window, cx));
                                        }
                                    }),
                            )
                            .when(count > 0, |el| {
                                el.child(
                                    Button::new("clear-cookies")
                                        .outline()
                                        .small()
                                        .label(if count == 1 {
                                            t!("cookies.delete_one").into_owned().to_owned()
                                        } else {
                                            t!("cookies.delete_n", n = count).into_owned()
                                        })
                                        .on_click(on_change(Box::new(|jar| jar.cookies.clear()))),
                                )
                            }),
                    ),
            )
        });
    }
}

fn cookie_row(
    cookie: &Cookie,
    domain: &str,
    ix: usize,
    muted: Hsla,
    on_edit: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_delete: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut facts = vec![format!("Path {}", cookie.path)];
    facts.push(match cookie.expires {
        Some(at) => t!("cookies.expires_at", at = expiry(at)).into_owned(),
        None => t!("cookies.kept").into_owned(),
    });
    if !cookie.host_only {
        facts.push(t!("cookies.subdomains").into_owned());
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
            Button::new(SharedString::from(format!("edit-{domain}-{ix}")))
                .ghost()
                .xsmall()
                .icon(Icon::new(Ph::Pencil))
                .tooltip(t!("cookies.edit").into_owned())
                .on_click(on_edit),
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

/// The cookie the form saved, and the slot it was in before an edit.
struct Saved {
    cookie: Cookie,
    original: Option<(String, String, String)>,
}

struct CookieForm {
    original: Option<(String, String, String)>,
    name: Entity<InputState>,
    value: Entity<InputState>,
    domain: Entity<InputState>,
    path: Entity<InputState>,
    expires: Entity<InputState>,
    secure: bool,
    http_only: bool,
    subdomains: bool,
    problem: Option<String>,
}

impl EventEmitter<Saved> for CookieForm {}

impl CookieForm {
    fn new(cookie: Option<Cookie>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft =
            cookie.as_ref().map(Draft::from_cookie).unwrap_or_else(|| Draft { path: "/".into(), ..Draft::default() });
        let input = |value: String, placeholder: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        Self {
            original: cookie.map(|c| (c.name, c.domain, c.path)),
            name: input(draft.name, "session".into(), window, cx),
            value: input(draft.value, String::new(), window, cx),
            domain: input(draft.domain, "api.example.com".into(), window, cx),
            path: input(draft.path, "/".into(), window, cx),
            expires: input(
                draft.expires.map(expiry).unwrap_or_default(),
                t!("cookies.expires_hint").into_owned(),
                window,
                cx,
            ),
            secure: draft.secure,
            http_only: draft.http_only,
            subdomains: draft.subdomains,
            problem: None,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let text = |input: &Entity<InputState>, cx: &App| input.read(cx).value().to_string();
        let expires_text = text(&self.expires, cx);
        let expires = match parse_expiry(&expires_text) {
            Ok(at) => at,
            Err(()) => {
                self.problem = Some(t!("cookies.bad_expires").into_owned());
                cx.notify();
                return;
            }
        };
        let draft = Draft {
            name: text(&self.name, cx),
            value: text(&self.value, cx),
            domain: text(&self.domain, cx),
            path: text(&self.path, cx),
            expires,
            secure: self.secure,
            http_only: self.http_only,
            subdomains: self.subdomains,
        };
        match draft.build(now_ms()) {
            Ok(cookie) => cx.emit(Saved { cookie, original: self.original.clone() }),
            Err(e) => {
                self.problem = Some(
                    match e {
                        DraftError::Name => t!("cookies.bad_name"),
                        DraftError::Value => t!("cookies.bad_value"),
                        DraftError::Domain => t!("cookies.bad_domain"),
                        DraftError::Path => t!("cookies.bad_path"),
                    }
                    .into_owned(),
                );
                cx.notify();
            }
        }
    }
}

/// Empty for a cookie kept until deleted; otherwise `YYYY-MM-DD` or
/// `YYYY-MM-DD HH:MM` in local time.
fn parse_expiry(text: &str) -> Result<Option<i64>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let civil = jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M", text)
        .or_else(|_| jiff::civil::Date::strptime("%Y-%m-%d", text).map(|d| d.at(23, 59, 0, 0)))
        .map_err(|_| ())?;
    civil.to_zoned_datetime(jiff::tz::TimeZone::system()).map(|z| Some(z.timestamp().as_millisecond())).map_err(|_| ())
}

impl Render for CookieForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let field = |label: String, input: &Entity<InputState>| {
            v_flex()
                .flex_1()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(label))
                .child(Input::new(input).small())
        };
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(field(t!("cookies.name").into_owned(), &self.name))
                    .child(field(t!("cookies.value").into_owned(), &self.value)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(field(t!("cookies.domain").into_owned(), &self.domain))
                    .child(div().w(px(140.)).child(field("Path".into(), &self.path))),
            )
            .child(field(t!("cookies.expires").into_owned(), &self.expires))
            .child(
                h_flex()
                    .gap_4()
                    .child(
                        Checkbox::new("cookie-subdomains")
                            .checked(self.subdomains)
                            .label(t!("cookies.subdomains").into_owned())
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.subdomains = *on;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("cookie-secure")
                            .checked(self.secure)
                            .label(t!("cookies.https_only").into_owned())
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.secure = *on;
                                cx.notify();
                            })),
                    )
                    .child(Checkbox::new("cookie-http-only").checked(self.http_only).label("HttpOnly").on_click(
                        cx.listener(|this, on: &bool, _, cx| {
                            this.http_only = *on;
                            cx.notify();
                        }),
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().text_xs().text_color(danger).children(self.problem.clone()))
                    .child(
                        Button::new("save-cookie")
                            .primary()
                            .small()
                            .label(t!("cookies.save").into_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{expiry, parse_expiry};

    #[test]
    fn expiry_reads_a_date_or_a_date_and_time() {
        assert_eq!(parse_expiry("  "), Ok(None));
        assert!(parse_expiry("2030-01-02").unwrap().is_some());
        let at = parse_expiry("2030-01-02 08:30").unwrap().unwrap();
        assert_eq!(expiry(at), "2030-01-02 08:30");
        assert_eq!(parse_expiry("tomorrow"), Err(()));
    }
}
