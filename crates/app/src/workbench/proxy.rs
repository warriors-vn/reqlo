//! The app-wide proxy: kept as a setting, applied to the HTTP client, and
//! changed in a dialog opened from Settings.

use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_http::{DEFAULT_BYPASS, ProxyMode, ProxySettings};
use rust_i18n::t;

use super::Workbench;

const PROXY_SETTING: &str = "proxy";

const MODES: [ProxyMode; 3] = [ProxyMode::System, ProxyMode::Off, ProxyMode::Manual];

fn mode_name(mode: ProxyMode) -> String {
    match mode {
        ProxyMode::System => t!("settings.system"),
        ProxyMode::Off => t!("proxy.off"),
        ProxyMode::Manual => t!("proxy.manual"),
    }
    .into_owned()
}

/// What the system's proxy variables say, for the System choice.
fn system_proxy() -> Option<String> {
    ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()).map(|v| format!("{name}={v}")))
}

/// One line for the Settings dialog.
pub(super) fn summary(proxy: &ProxySettings) -> String {
    match proxy.mode {
        ProxyMode::System => match system_proxy() {
            Some(found) => t!("proxy.system_found", found = found).into_owned(),
            None => t!("proxy.system_none").into_owned().to_owned(),
        },
        ProxyMode::Off => t!("proxy.off").into_owned().to_owned(),
        ProxyMode::Manual => without_password(proxy.url.trim()),
    }
}

/// `http://ann:secret@host` shows as `http://ann:•••@host`.
fn without_password(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut parsed) if parsed.password().is_some() => {
            let _ = parsed.set_password(Some("•••"));
            parsed.to_string().trim_end_matches('/').to_owned()
        }
        _ => url.to_owned(),
    }
}

/// The proxy choice saved in Settings.
pub(crate) fn saved(store: &reqlo_store::Store) -> ProxySettings {
    store
        .setting(PROXY_SETTING)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<ProxySettings>(&text).ok())
        .unwrap_or_default()
}

impl Workbench {
    /// Sends through the saved proxy choice; a choice that no longer works
    /// falls back to the system's.
    pub(super) fn load_proxy(&mut self) {
        let saved = saved(&self.store);
        if let Err(e) = self.net.set_proxy(saved) {
            eprintln!("reqlo: the saved proxy can't be used, so the system's is: {e}");
        }
    }

    fn save_proxy(&mut self, proxy: ProxySettings, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        proxy.check()?;
        self.net.set_proxy(proxy.clone())?;
        let text = (proxy != ProxySettings::default()).then(|| serde_json::to_string(&proxy).unwrap_or_default());
        if let Err(e) = self.store.set_setting(PROXY_SETTING, text.as_deref()) {
            self.notify_error(format!("The proxy works now but wasn't saved: {e}"), window, cx);
        } else {
            window.push_notification(Notification::success(format!("Requests go: {}", summary(&proxy))), cx);
        }
        cx.notify();
        Ok(())
    }

    pub(super) fn show_proxy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.net.proxy().clone();
        let form = cx.new(|cx| ProxyForm::new(current, window, cx));
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let form = form.clone();
            let this = this.clone();
            dialog
                .title(t!("settings.proxy").into_owned())
                .w(px(520.))
                .child(form.clone())
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().trigger(|b| b.outline().small().label(t!("common.cancel").into_owned())),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("save-proxy").primary().small().label(t!("common.save").into_owned()),
                            ),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let proxy = form.read(cx).settings(cx);
                    let saved = this.update(cx, |this, cx| this.save_proxy(proxy, window, cx));
                    match saved {
                        Ok(Ok(())) => true,
                        Ok(Err(e)) => {
                            form.update(cx, |f, cx| {
                                f.error = Some(e);
                                cx.notify();
                            });
                            false
                        }
                        Err(_) => true,
                    }
                })
        });
    }
}

pub(super) struct ProxyForm {
    mode: ProxyMode,
    url: Entity<InputState>,
    bypass: Entity<InputState>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl ProxyForm {
    fn new(current: ProxySettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let bypass_text = if current.mode == ProxyMode::Manual { current.bypass } else { DEFAULT_BYPASS.to_owned() };
        let url = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("http://proxy.example.com:8080");
            s.set_value(current.url, window, cx);
            s
        });
        let bypass = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("localhost, .internal, 10.0.0.0/8");
            s.set_value(bypass_text, window, cx);
            s
        });
        let clear = |this: &mut Self, _: Entity<InputState>, _: &InputEvent, cx: &mut Context<Self>| {
            if this.error.take().is_some() {
                cx.notify();
            }
        };
        let subscriptions = vec![cx.subscribe(&url, clear), cx.subscribe(&bypass, clear)];
        Self { mode: current.mode, url, bypass, error: None, _subscriptions: subscriptions }
    }

    fn settings(&self, cx: &App) -> ProxySettings {
        ProxySettings {
            mode: self.mode,
            url: self.url.read(cx).value().trim().to_owned(),
            bypass: self.bypass.read(cx).value().trim().to_owned(),
        }
    }
}

impl Render for ProxyForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let label = |text: String| div().text_xs().text_color(muted).child(text);
        let picker = ButtonGroup::new("proxy-mode")
            .outline()
            .small()
            .children(MODES.into_iter().enumerate().map(|(ix, mode)| {
                Button::new(SharedString::from(format!("proxy-{ix}")))
                    .label(mode_name(mode))
                    .flex_1()
                    .selected(mode == self.mode)
            }))
            .on_click(cx.listener(|this, picked: &Vec<usize>, window, cx| {
                let Some(&ix) = picked.first() else { return };
                this.mode = MODES[ix];
                this.error = None;
                if this.mode == ProxyMode::Manual {
                    this.url.update(cx, |s, cx| s.focus(window, cx));
                }
                cx.notify();
            }));
        let about = match self.mode {
            ProxyMode::System => match system_proxy() {
                Some(found) => t!("proxy.system_hint", found = found).into_owned(),
                None => "Uses HTTPS_PROXY, HTTP_PROXY, ALL_PROXY and NO_PROXY when they're set; none are now, \
                         so requests go straight to the server."
                    .to_owned(),
            },
            ProxyMode::Off => t!("proxy.off_hint").into_owned().to_owned(),
            ProxyMode::Manual => "HTTP, HTTPS and SOCKS5 proxies; put user:password@ before the host if it wants \
                                  a login. socks5h:// resolves names on the proxy."
                .to_owned(),
        };
        v_flex()
            .gap_3()
            .child(picker.w_full())
            .child(div().text_xs().text_color(muted).child(about))
            .when(self.mode == ProxyMode::Manual, |el| {
                el.child(
                    v_flex()
                        .gap_1()
                        .child(label(t!("proxy.address").into_owned()))
                        .child(Input::new(&self.url).small()),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(label(t!("proxy.bypass").into_owned()))
                        .child(Input::new(&self.bypass).small()),
                )
            })
            .when_some(self.error.clone(), |el, e| el.child(div().text_xs().text_color(danger).child(e)))
    }
}
