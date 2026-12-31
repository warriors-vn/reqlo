//! The settings dialog: appearance, what the workspace holds, where it is
//! kept, backup and restore, and erasing everything.

use std::borrow::Cow;
use std::path::Path;

use crate::i18n::plural;
use rust_i18n::t;

use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::export::{self, Export};
use reqlo_core::model::Workspace;
use reqlo_store::{SecretStorage, Store};

use super::Workbench;

const THEME_SETTING: &str = "theme";
const FONT_SETTING: &str = "fontSize";
const ACCENT_SETTING: &str = "accentColor";
/// Accent colours to pick from, by name and hue; the theme's own (black
/// on light, white on dark) when none is picked.
pub(super) const ACCENTS: [(&str, f32); 8] = [
    ("blue", 217.),
    ("indigo", 239.),
    ("violet", 262.),
    ("pink", 330.),
    ("red", 0.),
    ("orange", 25.),
    ("green", 142.),
    ("teal", 173.),
];
/// The text sizes zooming steps through; the theme's own is 16.
const FONT_SIZES: [f32; 10] = [12., 13., 14., 15., 16., 17., 18., 20., 22., 24.];
pub(super) const DEFAULT_FONT_SIZE: f32 = 16.;
/// "<kept copy id>><restored id>" after a restore, until it is undone or
/// another restore replaces it.
const UNDO_RESTORE: &str = "restoreUndo";

/// Light, dark, or whatever the system shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Appearance {
    Light,
    Dark,
    System,
}

impl Appearance {
    const ALL: [Appearance; 3] = [Self::Light, Self::Dark, Self::System];

    fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    fn label(self) -> SharedString {
        match self {
            Self::Light => t!("settings.light"),
            Self::Dark => t!("settings.dark"),
            Self::System => t!("settings.system"),
        }
        .into_owned()
        .into()
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == s)
    }

    /// The stored choice; System when there is none.
    pub(super) fn load(store: &Store) -> Self {
        store.setting(THEME_SETTING).ok().flatten().and_then(|s| Self::parse(&s)).unwrap_or(Self::System)
    }

    pub(super) fn apply(self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Light => Theme::change(ThemeMode::Light, Some(window), cx),
            Self::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
            Self::System => Theme::sync_system_appearance(Some(window), cx),
        }
        window.refresh();
    }
}

/// The stored text size; the default when there is none.
pub(super) fn load_font_size(store: &Store) -> f32 {
    store
        .setting(FONT_SETTING)
        .ok()
        .flatten()
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|s| FONT_SIZES.contains(s))
        .unwrap_or(DEFAULT_FONT_SIZE)
}

/// The stored accent colour's name, when it is one Reqlo knows.
pub(super) fn load_accent(store: &Store) -> Option<&'static str> {
    let name = store.setting(ACCENT_SETTING).ok().flatten()?;
    ACCENTS.iter().find(|(n, _)| *n == name).map(|(n, _)| *n)
}

/// The accent's colour in a light or dark theme, as a swatch shows it.
pub(super) fn accent_color(hue: f32, dark: bool) -> Hsla {
    let (s, l) = if dark { (0.75, 0.62) } else { (0.7, 0.42) };
    hsla(hue / 360., s, l, 1.)
}

/// Colours buttons, links, focus rings, the caret and selected rows with
/// the accent. Run after the mode is set, which resets them.
fn apply_accent(accent: Option<&str>, window: &mut Window, cx: &mut App) {
    let Some(&(_, hue)) = accent.and_then(|a| ACCENTS.iter().find(|(n, _)| *n == a)) else { return };
    Theme::update(cx, |t| {
        let dark = t.mode.is_dark();
        let c = accent_color(hue, dark);
        let shade = |dl: f32| Hsla { l: (c.l + dl).clamp(0., 1.), ..c };
        t.primary = c;
        t.primary_hover = shade(if dark { 0.06 } else { -0.06 });
        t.primary_active = shade(if dark { 0.1 } else { -0.1 });
        t.primary_foreground = if dark { hsla(hue / 360., 0.4, 0.08, 1.) } else { hsla(0., 0., 1., 1.) };
        t.button_primary = t.primary;
        t.button_primary_hover = t.primary_hover;
        t.button_primary_active = t.primary_active;
        t.button_primary_foreground = t.primary_foreground;
        t.ring = c;
        t.link = c;
        t.link_hover = t.primary_hover;
        t.link_active = t.primary_active;
        t.caret = c;
        t.selection = c.opacity(0.28);
        t.switch = c;
        t.slider_bar = c;
        t.progress_bar = c;
        t.drag_border = c;
        t.list_active = c.opacity(0.12);
        t.list_active_border = c;
    });
    window.refresh();
}

/// Sizes the whole interface's text, and the spacing measured in it.
fn apply_font_size(size: f32, window: &mut Window, cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.font_size = px(size);
        theme.mono_font_size = px((size * 13. / 16.).round());
    });
    window.refresh();
}

impl Workbench {
    /// Light or dark, and the text size, as chosen.
    pub(super) fn apply_look(&self, window: &mut Window, cx: &mut App) {
        self.appearance.apply(window, cx);
        apply_accent(self.accent, window, cx);
        apply_font_size(self.font_size, window, cx);
    }

    /// Steps the text size up (`1`) or down (`-1`), or back to the
    /// default (`0`).
    pub(super) fn zoom(&mut self, step: i32, window: &mut Window, cx: &mut Context<Self>) {
        let at = FONT_SIZES.iter().position(|s| *s == self.font_size).unwrap_or(4) as i32;
        let size = match step {
            0 => DEFAULT_FONT_SIZE,
            _ => FONT_SIZES[(at + step).clamp(0, FONT_SIZES.len() as i32 - 1) as usize],
        };
        if size == self.font_size {
            return;
        }
        self.font_size = size;
        let stored = (size != DEFAULT_FONT_SIZE).then(|| size.to_string());
        let _ = self.store.set_setting(FONT_SETTING, stored.as_deref());
        apply_font_size(size, window, cx);
        cx.notify();
    }

    /// Picks an accent colour (`None`: the theme's own).
    pub(super) fn set_accent(&mut self, accent: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        self.accent = accent;
        let _ = self.store.set_setting(ACCENT_SETTING, accent);
        self.apply_look(window, cx);
        cx.notify();
    }

    pub(super) fn set_appearance(&mut self, appearance: Appearance, window: &mut Window, cx: &mut Context<Self>) {
        self.appearance = appearance;
        let _ = self.store.set_setting(THEME_SETTING, Some(appearance.as_str()));
        self.apply_look(window, cx);
        cx.notify();
    }

    pub(super) fn set_language(&mut self, code: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        crate::i18n::pick(&self.store, code);
        window.refresh();
        cx.notify();
    }

    /// Follows the system's light or dark when the choice is System.
    pub(super) fn on_system_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.appearance == Appearance::System {
            self.apply_look(window, cx);
        }
    }

    /// The workspace kept by the last restore, and the one that replaced it.
    fn restore_undo(&self) -> Option<(String, String)> {
        let saved = self.store.setting(UNDO_RESTORE).ok().flatten()?;
        let (kept, restored) = saved.split_once('>')?;
        Some((kept.to_owned(), restored.to_owned()))
    }

    pub(super) fn confirm_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.close_dialog(cx);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .confirm()
                .title(t!("restore.confirm_title").into_owned())
                .description(t!("restore.confirm_text").into_owned())
                .ok_text(t!("restore.choose_file").into_owned())
                .on_ok(move |_, window, cx| {
                    let _ = this.update(cx, |wb, cx| wb.pick_backup(window, cx));
                    true
                })
        });
    }

    fn pick_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = crate::files::pick(false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = paths.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update_in(cx, |this, window, cx| this.restore_from(&path, window, cx));
        })
        .detach();
    }

    pub(super) fn restore_from(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let failed = |why: String| t!("restore.failed", why = why).into_owned();
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => return self.notify_error(failed(t!("restore.unreadable", error = e).into_owned()), window, cx),
        };
        let backup = match export::parse(&text) {
            Ok(Export::Workspace(w)) => w,
            Ok(Export::Collection(_)) => {
                return self.notify_error(failed(t!("restore.not_a_backup").into_owned()), window, cx);
            }
            Err(e) => return self.notify_error(failed(e.to_string()), window, cx),
        };
        self.restore_export(backup, window, cx);
    }

    /// Makes `backup` this workspace, keeping the one it replaces so the
    /// restore can be undone.
    pub(super) fn restore_export(
        &mut self,
        backup: export::WorkspaceExport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let failed = |why: String| t!("restore.failed", why = why).into_owned();
        let title = t!("restore.done", name = backup.workspace.name).into_owned();
        let counts = [
            plural("restore.requests", backup.requests.len()),
            plural("restore.environments", backup.environments.len()),
            plural("restore.history", backup.history.len()),
        ]
        .join(" · ");
        let kept = self.data.workspace.id.clone();
        let restored = match self.store.import(Export::Workspace(backup), &kept) {
            Ok(id) => id,
            Err(e) => return self.notify_error(failed(e.to_string()), window, cx),
        };
        // One undo at a time: the copy an earlier restore kept goes now.
        if let Some((older, _)) = self.restore_undo()
            && older != kept
        {
            let _ = self.store.delete_workspace(&older);
        }
        let _ = self.store.set_setting(UNDO_RESTORE, Some(&format!("{kept}>{restored}")));
        self.switch_workspace(&restored, window, cx);
        let wb = cx.entity().downgrade();
        let note = Notification::success(counts).title(title).action(move |_, _, cx| {
            let (wb, note) = (wb.clone(), cx.entity().downgrade());
            Button::new("undo-restore").small().outline().label(t!("common.undo").into_owned()).on_click(
                move |_, window, cx| {
                    let _ = wb.update(cx, |wb, cx| wb.undo_restore(window, cx));
                    let _ = note.update(cx, |n, cx| n.dismiss(window, cx));
                },
            )
        });
        window.push_notification(note, cx);
    }

    /// Back to the workspace the last restore replaced; the restored one goes.
    fn undo_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kept, restored)) = self.restore_undo() else { return };
        let _ = self.store.set_setting(UNDO_RESTORE, None);
        if !matches!(self.store.get::<Workspace>(&kept), Ok(Some(_))) {
            return self.notify_error(t!("restore.kept_gone").into_owned(), window, cx);
        }
        self.switch_workspace(&kept, window, cx);
        if let Err(e) = self.store.delete_workspace(&restored) {
            self.notify_error(t!("restore.remove_failed", error = e).into_owned(), window, cx);
        }
        window.push_notification(Notification::info(t!("restore.undone").into_owned()), cx);
    }

    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.close_dialog(cx);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .confirm()
                .title(t!("erase.confirm_title").into_owned())
                .description(t!("erase.confirm_text").into_owned())
                .ok_text(t!("erase.confirm").into_owned())
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let _ = this.update(cx, |wb, cx| wb.reset_data(window, cx));
                    true
                })
        });
    }

    fn reset_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fresh = self
            .store
            .reset(&[THEME_SETTING, FONT_SETTING, ACCENT_SETTING, crate::i18n::SETTING])
            .and_then(|_| self.store.ensure_workspace());
        match fresh {
            Ok(ws) => {
                self.onboarding = super::onboarding::Onboarding::load(&self.store, &ws.id);
                self.switch_workspace(&ws.id, window, cx);
                window.push_notification(Notification::info(t!("erase.done").into_owned()), cx);
            }
            Err(e) => self.notify_error(t!("erase.failed", error = e).into_owned(), window, cx),
        }
    }

    pub(super) fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let storage = Store::default_path().display().to_string();
        let secrets = match self.store.secret_storage() {
            SecretStorage::Keyring => t!("settings.secrets_keyring").into_owned(),
            SecretStorage::Memory => t!("settings.secrets_memory").into_owned(),
            SecretStorage::Plain(why) => t!("settings.secrets_plain", why = why).into_owned(),
        };
        let lost = self.store.unreadable_secrets();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(wb) = this.upgrade() else { return dialog };
            let language = crate::i18n::picked(&wb.read(cx).store);
            let update_check = wb.read(cx).update_check_on();
            let net_speed = wb.read(cx).net_speed();
            let auto_backup = wb.read(cx).auto_backup_on();
            let backups = wb.read(cx).backups_dir().map(|d| super::backup::list(&d)).unwrap_or_default();
            let font_size = wb.read(cx).font_size;
            let accent = wb.read(cx).accent;
            let (appearance, can_undo, name, collections, requests, environments, proxy, certs) = {
                let wb = wb.read(cx);
                (
                    wb.appearance,
                    wb.restore_undo().is_some(),
                    wb.data.workspace.name.clone(),
                    wb.data.collections.len(),
                    wb.data.requests.len(),
                    wb.data.environments.len(),
                    super::proxy::summary(wb.net.proxy()),
                    super::certs::summary(wb.net.certs()),
                )
            };
            let muted = cx.theme().muted_foreground;
            let border = cx.theme().border;
            let section =
                |label: Cow<'static, str>| v_flex().gap_1().child(div().text_xs().text_color(muted).child(label));
            let row = |k: Cow<'static, str>, v: String| {
                h_flex()
                    .justify_between()
                    .gap_4()
                    .py_1()
                    .border_b_1()
                    .border_color(border)
                    .text_sm()
                    .child(div().flex_none().text_color(muted).child(k))
                    .child(div().min_w_0().truncate().child(v))
            };
            let on_wb = |f: fn(&mut Workbench, &mut Window, &mut Context<Workbench>)| {
                let wb = wb.downgrade();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = wb.update(cx, |wb, cx| f(wb, window, cx));
                }
            };
            // A setting with a button that opens its own dialog.
            let opens = |label: Cow<'static, str>,
                         value: String,
                         id: &'static str,
                         f: fn(&mut Workbench, &mut Window, &mut Context<Workbench>)| {
                h_flex()
                    .justify_between()
                    .gap_4()
                    .py_1()
                    .border_b_1()
                    .border_color(border)
                    .text_sm()
                    .child(div().flex_none().text_color(muted).child(label))
                    .child(h_flex().min_w_0().gap_2().child(div().min_w_0().truncate().child(value)).child(
                        Button::new(id).outline().xsmall().label(t!("common.change").into_owned()).on_click(on_wb(f)),
                    ))
            };
            let modifier = if cfg!(target_os = "macos") { "⌘ Command" } else { "Ctrl" };

            let picker = ButtonGroup::new("appearance")
                .outline()
                .small()
                .children(
                    Appearance::ALL
                        .into_iter()
                        .map(|a| Button::new(a.as_str()).label(a.label()).flex_1().selected(a == appearance)),
                )
                .on_click({
                    let wb = wb.downgrade();
                    move |picked: &Vec<usize>, window, cx| {
                        let Some(&ix) = picked.first() else { return };
                        let _ = wb.update(cx, |wb, cx| wb.set_appearance(Appearance::ALL[ix], window, cx));
                    }
                });

            let languages = ButtonGroup::new("language")
                .outline()
                .small()
                .child(
                    Button::new("language-system")
                        .label(t!("settings.language_system").into_owned())
                        .flex_1()
                        .selected(language.is_none()),
                )
                .children(crate::i18n::LANGUAGES.iter().map(|(code, name)| {
                    Button::new(*code).label(*name).flex_1().selected(language.as_deref() == Some(*code))
                }))
                .on_click({
                    let wb = wb.downgrade();
                    move |picked: &Vec<usize>, window, cx| {
                        let Some(&ix) = picked.first() else { return };
                        let code = ix.checked_sub(1).map(|i| crate::i18n::LANGUAGES[i].0);
                        let _ = wb.update(cx, |wb, cx| wb.set_language(code, window, cx));
                    }
                });

            let zoom = |id: &'static str, label: SharedString, step: i32, disabled: bool| {
                let wb = wb.downgrade();
                Button::new(id).outline().xsmall().label(label).disabled(disabled).on_click(move |_, window, cx| {
                    let _ = wb.update(cx, |wb, cx| wb.zoom(step, window, cx));
                })
            };
            let text_size = h_flex()
                .justify_between()
                .gap_4()
                .text_sm()
                .child(div().text_color(muted).child(t!("settings.text_size").into_owned()))
                .child(
                    h_flex()
                        .gap_1()
                        .child(zoom("text-smaller", "A−".into(), -1, font_size <= FONT_SIZES[0]))
                        .child(div().w(px(36.)).text_center().child(format!("{}", font_size as u32)))
                        .child(zoom("text-larger", "A+".into(), 1, font_size >= FONT_SIZES[FONT_SIZES.len() - 1]))
                        .child(zoom(
                            "text-default",
                            t!("settings.text_size_default").into_owned().into(),
                            0,
                            font_size == DEFAULT_FONT_SIZE,
                        )),
                );

            let dark = cx.theme().mode.is_dark();
            let (foreground, background) = (cx.theme().foreground, cx.theme().background);
            let swatch = |id: &'static str, color: Hsla, picked: Option<&'static str>| {
                let wb = wb.downgrade();
                let selected = accent == picked;
                div()
                    .id(id)
                    .size(px(24.))
                    .flex_none()
                    .rounded_full()
                    .border_2()
                    .border_color(if selected { foreground } else { background })
                    .p(px(2.))
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(color))
                    .on_click(move |_, window, cx| {
                        let _ = wb.update(cx, |wb, cx| wb.set_accent(picked, window, cx));
                    })
            };
            let default_color = if dark { hsla(0., 0., 0.98, 1.) } else { hsla(0., 0., 0.09, 1.) };
            let accents =
                h_flex()
                    .justify_between()
                    .gap_4()
                    .text_sm()
                    .child(div().text_color(muted).child(t!("settings.accent").into_owned()))
                    .child(h_flex().gap_1().child(swatch("accent-default", default_color, None)).children(
                        ACCENTS.iter().map(|(name, hue)| swatch(name, accent_color(*hue, dark), Some(*name))),
                    ));

            dialog.title(t!("settings.title").into_owned()).w(px(480.)).child(
                v_flex()
                    .gap_5()
                    .child(section(t!("settings.appearance")).child(picker.w_full()).child(accents).child(text_size))
                    .child(
                        section(t!("settings.language"))
                            .child(languages.w_full())
                            .child(div().text_xs().text_color(muted).child(t!("settings.language_hint").into_owned())),
                    )
                    .child(
                        section(t!("settings.workspace"))
                            .child(row(t!("settings.name"), name))
                            .child(row(t!("settings.collections"), collections.to_string()))
                            .child(row(t!("settings.requests"), requests.to_string()))
                            .child(row(t!("settings.environments"), environments.to_string())),
                    )
                    .child(
                        section(t!("settings.network"))
                            .child(opens(t!("settings.proxy"), proxy, "settings-proxy", |wb, window, cx| {
                                wb.show_proxy(window, cx)
                            }))
                            .child(opens(
                                t!("settings.client_certificates"),
                                certs,
                                "settings-certs",
                                |wb, window, cx| wb.show_certs(window, cx),
                            ))
                            .child(div().pt_2().text_sm().child(t!("throttle.label").into_owned()))
                            .child(
                                ButtonGroup::new("net-speed-picker")
                                    .outline()
                                    .small()
                                    .w_full()
                                    .children(super::throttle::NetSpeed::ALL.into_iter().map(|s| {
                                        Button::new(SharedString::from(format!("net-speed-{s:?}")))
                                            .label(s.label())
                                            .flex_1()
                                            .selected(s == net_speed)
                                    }))
                                    .on_click({
                                        let wb = wb.downgrade();
                                        move |picked: &Vec<usize>, _, cx| {
                                            let Some(&ix) = picked.first() else { return };
                                            let speed = super::throttle::NetSpeed::ALL[ix];
                                            let _ = wb.update(cx, |wb, cx| wb.set_net_speed(speed, cx));
                                        }
                                    }),
                            )
                            .child(div().text_xs().text_color(muted).child(t!("throttle.hint").into_owned())),
                    )
                    .child(
                        section(t!("settings.platform"))
                            .child(row(t!("settings.storage"), storage.clone()))
                            .child(row(t!("settings.secrets"), secrets.clone()))
                            .when(lost > 0, |s| {
                                s.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().danger)
                                        .child(crate::i18n::plural("settings.secrets_lost", lost)),
                                )
                            })
                            .child(row(t!("settings.os_modifier"), modifier.into())),
                    )
                    .child(
                        section(t!("update.section"))
                            .child(
                                Switch::new("settings-update-check")
                                    .checked(update_check)
                                    .label(t!("update.switch").into_owned())
                                    .on_click({
                                        let wb = wb.downgrade();
                                        move |on: &bool, window, cx| {
                                            let on = *on;
                                            let _ = wb.update(cx, |wb, cx| wb.set_update_check(on, window, cx));
                                        }
                                    }),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div().flex_1().text_sm().text_color(muted).child(
                                            t!("update.current", current = env!("CARGO_PKG_VERSION")).into_owned(),
                                        ),
                                    )
                                    .child(
                                        Button::new("settings-check-update")
                                            .outline()
                                            .small()
                                            .label(t!("update.check_now").into_owned())
                                            .on_click(on_wb(Workbench::check_for_update_now)),
                                    ),
                            ),
                    )
                    .child(
                        section(t!("settings.backup"))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("settings-export")
                                            .outline()
                                            .small()
                                            .label(t!("settings.export_backup").into_owned())
                                            .on_click(on_wb(|wb, window, cx| wb.export(window, cx))),
                                    )
                                    .child(
                                        Button::new("settings-restore")
                                            .outline()
                                            .small()
                                            .label(t!("settings.restore_backup").into_owned())
                                            .on_click(on_wb(|wb, window, cx| wb.confirm_restore(window, cx))),
                                    )
                                    .when(can_undo, |el| {
                                        el.child(
                                            Button::new("settings-undo-restore")
                                                .ghost()
                                                .small()
                                                .label(t!("settings.undo_restore").into_owned())
                                                .on_click(on_wb(|wb, window, cx| wb.undo_restore(window, cx))),
                                        )
                                    }),
                            )
                            .child(div().text_xs().text_color(muted).child(t!("settings.backup_hint").into_owned()))
                            .child(
                                Switch::new("settings-auto-backup")
                                    .checked(auto_backup)
                                    .label(t!("backup.switch", n = super::backup::KEEP).into_owned())
                                    .on_click({
                                        let wb = wb.downgrade();
                                        move |on: &bool, _, cx| {
                                            let on = *on;
                                            let _ = wb.update(cx, |wb, cx| wb.set_auto_backup(on, cx));
                                        }
                                    }),
                            )
                            .children(backups.into_iter().enumerate().map(|(i, b)| {
                                let wb = wb.downgrade();
                                let size = crate::theme::format_bytes(b.size as usize);
                                h_flex()
                                    .justify_between()
                                    .gap_4()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(border)
                                    .text_sm()
                                    .child(div().child(b.day.clone()))
                                    .child(
                                        h_flex().gap_2().child(div().text_xs().text_color(muted).child(size)).child(
                                            Button::new(("restore-day", i))
                                                .outline()
                                                .xsmall()
                                                .label(t!("backup.restore").into_owned())
                                                .on_click(move |_, window, cx| {
                                                    let b = b.clone();
                                                    let _ = wb
                                                        .update(cx, |wb, cx| wb.confirm_restore_backup(b, window, cx));
                                                }),
                                        ),
                                    )
                            })),
                    )
                    .child(
                        section(t!("settings.danger_zone")).child(
                            h_flex().child(
                                Button::new("settings-reset")
                                    .danger()
                                    .small()
                                    .label(t!("settings.erase").into_owned())
                                    .on_click(on_wb(|wb, window, cx| wb.confirm_reset(window, cx))),
                            ),
                        ),
                    ),
            )
        });
    }
}
