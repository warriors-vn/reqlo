//! Client certificates (mutual TLS): kept as an app-wide setting, given to
//! the HTTP client, and managed in a dialog opened from Settings.

use crate::i18n::plural;
use rust_i18n::t;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_http::ClientCert;

use super::Workbench;

const CERTS_SETTING: &str = "clientCerts";

/// One line for the Settings dialog.
pub(super) fn summary(certs: &[ClientCert]) -> String {
    match certs {
        [] => t!("preview.none").into_owned().to_owned(),
        [one] => one.host.clone(),
        many => format!("{} hosts", many.len()),
    }
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_owned())
}

/// The client certificates saved in Settings.
pub(crate) fn saved(store: &reqlo_store::Store) -> Vec<ClientCert> {
    store
        .setting(CERTS_SETTING)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str::<Vec<ClientCert>>(&text).ok())
        .unwrap_or_default()
}

impl Workbench {
    pub(super) fn load_certs(&mut self) {
        let saved = saved(&self.store);
        if let Err(e) = self.net.set_certs(saved) {
            eprintln!("reqlo: the saved client certificates can't be used: {e}");
        }
    }

    fn save_certs(
        &mut self,
        certs: Vec<ClientCert>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.net.set_certs(certs.clone())?;
        let text = (!certs.is_empty()).then(|| serde_json::to_string(&certs).unwrap_or_default());
        if let Err(e) = self.store.set_setting(CERTS_SETTING, text.as_deref()) {
            self.notify_error(t!("certs.not_saved", error = e).into_owned(), window, cx);
        } else {
            let note = match certs.len() {
                0 => t!("certs.none_now").into_owned().to_owned(),
                n => plural("certs.saved", n),
            };
            window.push_notification(Notification::success(note), cx);
        }
        cx.notify();
        Ok(())
    }

    pub(super) fn show_certs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.net.certs().to_vec();
        let form = cx.new(|cx| CertsForm::new(current, window, cx));
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let form = form.clone();
            let this = this.clone();
            dialog
                .title(t!("settings.client_certificates").into_owned())
                .w(px(600.))
                .child(form.clone())
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().trigger(|b| b.outline().small().label(t!("common.cancel").into_owned())),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("save-certs").primary().small().label(t!("common.save").into_owned()),
                            ),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let certs = form.read(cx).certs.clone();
                    match this.update(cx, |this, cx| this.save_certs(certs, window, cx)) {
                        Ok(Err(e)) => {
                            form.update(cx, |f, cx| {
                                f.error = Some(e);
                                cx.notify();
                            });
                            false
                        }
                        _ => true,
                    }
                })
        });
    }
}

#[derive(Clone, Copy)]
enum Pick {
    Cert,
    Key,
}

pub(super) struct CertsForm {
    certs: Vec<ClientCert>,
    host: Entity<InputState>,
    cert: Option<String>,
    key: Option<String>,
    error: Option<String>,
    /// Set by `add`, which has no window to clear the input with.
    clear_host: bool,
    _subscription: Subscription,
}

impl CertsForm {
    fn new(certs: Vec<ClientCert>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("api.example.com, *.example.com or host:8443"));
        let subscription = cx.subscribe(&host, |this: &mut Self, _, e: &InputEvent, cx| match e {
            InputEvent::Change => {
                if this.error.take().is_some() {
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => this.add(cx),
            _ => {}
        });
        Self { certs, host, cert: None, key: None, error: None, clear_host: false, _subscription: subscription }
    }

    fn pick(&mut self, which: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let picked = crate::files::pick(false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = picked.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update(cx, |this, cx| {
                let path = Some(path.display().to_string());
                match which {
                    Pick::Cert => this.cert = path,
                    Pick::Key => this.key = path,
                }
                this.error = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// Adds what the form holds, once the files read as a certificate and key.
    fn add(&mut self, cx: &mut Context<Self>) {
        let host = self.host.read(cx).value().trim().to_owned();
        let cert = ClientCert {
            host: host.clone(),
            cert: self.cert.clone().unwrap_or_default(),
            key: self.key.clone().unwrap_or_default(),
        };
        let checked = if host.is_empty() {
            Err(t!("certs.need_host").into_owned().to_owned())
        } else if self.certs.iter().any(|c| c.host.eq_ignore_ascii_case(&host)) {
            Err(format!("{host} has a certificate already; remove it first."))
        } else {
            cert.identity().map(|_| ())
        };
        match checked {
            Ok(()) => {
                self.certs.push(cert);
                self.cert = None;
                self.key = None;
                self.error = None;
                // The input is cleared on the next render, which has a window.
                self.clear_host = true;
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }
}

impl Render for CertsForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.clear_host) {
            self.host.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let label = |text: String| div().text_xs().text_color(muted).child(text);

        let list = if self.certs.is_empty() {
            div().py_2().text_sm().text_color(muted).child(t!("certs.empty").into_owned()).into_any_element()
        } else {
            v_flex()
                .children(self.certs.iter().enumerate().map(|(ix, c)| {
                    let files = if c.key.is_empty() {
                        file_name(&c.cert)
                    } else {
                        format!("{} + {}", file_name(&c.cert), file_name(&c.key))
                    };
                    h_flex()
                        .gap_2()
                        .py_1()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(c.host.clone()))
                                .child(div().text_xs().text_color(muted).truncate().child(files)),
                        )
                        .child(
                            Button::new(("remove-cert", ix))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip(t!("certs.remove").into_owned())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.certs.remove(ix);
                                    cx.notify();
                                })),
                        )
                }))
                .into_any_element()
        };

        let file_button = |id: &'static str, which: Pick, picked: &Option<String>, empty: String| {
            let text = picked.as_deref().map(file_name).unwrap_or_else(|| empty.to_owned());
            Button::new(id)
                .outline()
                .small()
                .label(text)
                .on_click(cx.listener(move |this, _, window, cx| this.pick(which, window, cx)))
        };

        v_flex()
            .gap_3()
            .child(div().text_xs().text_color(muted).child(
                "Shown to an HTTPS server that asks for one, chosen by the request's host. PEM files: the \
                 certificate, and its key unless it's in the same file. Saved as file paths, not copied.",
            ))
            .child(list)
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(label(t!("certs.host").into_owned()))
                            .child(Input::new(&self.host).small()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(file_button("pick-cert", Pick::Cert, &self.cert, t!("certs.cert_file").into_owned()))
                            .child(file_button("pick-key", Pick::Key, &self.key, t!("certs.key_file").into_owned()))
                            .child(div().flex_1())
                            .child(
                                Button::new("add-cert")
                                    .small()
                                    .label(t!("certs.add").into_owned())
                                    .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                            ),
                    ),
            )
            .when_some(self.error.clone(), |el, e| el.child(div().text_xs().text_color(danger).child(e)))
    }
}
