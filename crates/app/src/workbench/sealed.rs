//! Exporting a workspace with a password, and opening such a file on
//! import. Without a password an export leaves secrets out; with one it
//! keeps them and encrypts the whole file.

use rust_i18n::t;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::sealed::{self, OpenError};

use super::{Workbench, slug};

impl Workbench {
    /// Asks for an optional password, then exports the workspace.
    pub(super) fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| PasswordForm::new(true, window, cx));
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let form = form.clone();
            let this = this.clone();
            dialog
                .title(t!("sealed.export_title").into_owned())
                .w(px(460.))
                .child(form.clone())
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().trigger(|b| b.outline().small().label(t!("common.cancel").into_owned())),
                        )
                        .child(DialogAction::new().child(
                            Button::new("sealed-export").primary().small().label(t!("sealed.export").into_owned()),
                        )),
                )
                .on_ok(move |_, window, cx| {
                    let Some(password) = form.update(cx, |f, cx| f.checked(cx)) else { return false };
                    let _ = this.update(cx, |this, cx| match password {
                        None => this.export_plain(window, cx),
                        Some(p) => this.export_sealed(p, window, cx),
                    });
                    true
                })
        });
    }

    /// Everything, secrets too, encrypted with `password`.
    fn export_sealed(&mut self, password: String, window: &mut Window, cx: &mut Context<Self>) {
        let export = match self.store.export_workspace(&self.data.workspace.id) {
            Ok(Some(e)) => e,
            Ok(None) => return,
            Err(e) => return self.notify_error(t!("words.export_failed", error = e).into_owned(), window, cx),
        };
        let json = match serde_json::to_string_pretty(&export) {
            Ok(j) => j,
            Err(e) => return self.notify_error(t!("words.export_failed", error = e).into_owned(), window, cx),
        };
        let name = format!("{}.reqlo.json", slug(&self.data.workspace.name));
        let sealing = cx.background_spawn(async move { sealed::seal(&json, &password) });
        cx.spawn_in(window, async move |this, cx| {
            let text = sealing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.save_export(name, Ok(text), Some(t!("sealed.kept").into_owned()), window, cx)
            });
        })
        .detach();
    }

    /// A sealed export was picked to import: asks its password, opens it
    /// and goes on importing what's inside.
    pub(super) fn ask_import_password(
        &mut self,
        path: std::path::PathBuf,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = cx.new(|cx| PasswordForm::new(false, window, cx));
        let this = cx.entity().downgrade();
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        window.open_dialog(cx, move |dialog, _, _| {
            let (form, this, path, text) = (form.clone(), this.clone(), path.clone(), text.clone());
            dialog
                .title(t!("sealed.import_title", file = file).into_owned())
                .w(px(460.))
                .child(form.clone())
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().trigger(|b| b.outline().small().label(t!("common.cancel").into_owned())),
                        )
                        .child(
                            DialogAction::new().child(
                                Button::new("sealed-open").primary().small().label(t!("sealed.open").into_owned()),
                            ),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let Some(Some(password)) = form.update(cx, |f, cx| f.checked(cx)) else { return false };
                    let (path, text) = (path.clone(), text.clone());
                    let _ = this.update(cx, |this, cx| this.open_sealed(path, text, password, window, cx));
                    true
                })
        });
    }

    fn open_sealed(
        &mut self,
        path: std::path::PathBuf,
        text: String,
        password: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opening = cx.background_spawn({
            let text = text.clone();
            async move { sealed::open(&text, &password) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = opening.await;
            let _ = this.update_in(cx, |this, window, cx| match opened {
                Ok(plain) => this.import_text(&path, plain, window, cx),
                Err(OpenError::WrongPassword) => {
                    window.push_notification(Notification::error(t!("sealed.wrong").into_owned()), cx);
                    this.ask_import_password(path, text, window, cx);
                }
                Err(e) => this.notify_error(t!("import.failed", error = e).into_owned(), window, cx),
            });
        })
        .detach();
    }
}

/// One password box, or two to set one; says what's wrong.
struct PasswordForm {
    /// Setting a password (export) rather than giving one (import).
    setting: bool,
    password: Entity<InputState>,
    again: Entity<InputState>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl PasswordForm {
    fn new(setting: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |placeholder: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(true))
        };
        let password = input(t!("sealed.password").into_owned(), window, cx);
        let again = input(t!("sealed.again").into_owned(), window, cx);
        password.update(cx, |s, cx| s.focus(window, cx));
        let clear = |this: &mut Self, _: Entity<InputState>, e: &InputEvent, cx: &mut Context<Self>| {
            if matches!(e, InputEvent::Change) && this.error.take().is_some() {
                cx.notify();
            }
        };
        let subscriptions = vec![cx.subscribe(&password, clear), cx.subscribe(&again, clear)];
        Self { setting, password, again, error: None, _subscriptions: subscriptions }
    }

    /// The password to use (`Some(None)`: none, export in the clear), or
    /// `None` with the reason shown.
    fn checked(&mut self, cx: &mut Context<Self>) -> Option<Option<String>> {
        let password = self.password.read(cx).value().to_string();
        let again = self.again.read(cx).value().to_string();
        let error = if password.is_empty() && (!self.setting || !again.is_empty()) {
            Some(t!("sealed.empty").into_owned())
        } else if self.setting && password != again {
            Some(t!("sealed.mismatch").into_owned())
        } else {
            None
        };
        if error.is_some() {
            self.error = error;
            cx.notify();
            return None;
        }
        Some((!password.is_empty()).then_some(password))
    }
}

impl Render for PasswordForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let hint = if self.setting { t!("sealed.export_hint") } else { t!("sealed.import_hint") };
        v_flex()
            .gap_2()
            .child(div().text_xs().text_color(muted).child(hint.into_owned()))
            .child(Input::new(&self.password).small().mask_toggle())
            .when(self.setting, |el| el.child(Input::new(&self.again).small().mask_toggle()))
            .when_some(self.error.clone(), |el, e| {
                el.child(div().id("sealed-error").text_xs().text_color(danger).child(e))
            })
    }
}
