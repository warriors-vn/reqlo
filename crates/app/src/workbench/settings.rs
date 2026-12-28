//! The settings dialog: appearance, what the workspace holds, where it is
//! kept, backup and restore, and erasing everything.

use std::path::Path;

use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::export::{self, Export};
use reqlo_core::model::Workspace;
use reqlo_store::Store;

use super::Workbench;

const THEME_SETTING: &str = "theme";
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

    fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::System => "System",
        }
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

impl Workbench {
    pub(super) fn set_appearance(&mut self, appearance: Appearance, window: &mut Window, cx: &mut Context<Self>) {
        self.appearance = appearance;
        let _ = self.store.set_setting(THEME_SETTING, Some(appearance.as_str()));
        appearance.apply(window, cx);
        cx.notify();
    }

    /// Follows the system's light or dark when the choice is System.
    pub(super) fn on_system_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.appearance == Appearance::System {
            Appearance::System.apply(window, cx);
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
                .title("Restore a workspace backup?")
                .description(
                    "The workspace in the backup file replaces this one. This one is kept, so the restore can be undone.",
                )
                .ok_text("Choose backup file")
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
        let failed = |why: String| format!("Restore failed: {why} Nothing was changed.");
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => return self.notify_error(failed(format!("couldn't read the file ({e}).")), window, cx),
        };
        let backup = match export::parse(&text) {
            Ok(Export::Workspace(w)) => w,
            Ok(Export::Collection(_)) => {
                let why = "this is a collection, not a workspace backup. Import adds it to this workspace instead.";
                return self.notify_error(failed(why.into()), window, cx);
            }
            Err(e) => return self.notify_error(failed(e.to_string()), window, cx),
        };
        let title = format!("Restored “{}”", backup.workspace.name);
        let count = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let counts = [
            count(backup.requests.len(), "request", "requests"),
            count(backup.environments.len(), "environment", "environments"),
            count(backup.history.len(), "history entry", "history entries"),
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
            Button::new("undo-restore").small().outline().label("Undo").on_click(move |_, window, cx| {
                let _ = wb.update(cx, |wb, cx| wb.undo_restore(window, cx));
                let _ = note.update(cx, |n, cx| n.dismiss(window, cx));
            })
        });
        window.push_notification(note, cx);
    }

    /// Back to the workspace the last restore replaced; the restored one goes.
    fn undo_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kept, restored)) = self.restore_undo() else { return };
        let _ = self.store.set_setting(UNDO_RESTORE, None);
        if !matches!(self.store.get::<Workspace>(&kept), Ok(Some(_))) {
            return self.notify_error("The workspace kept before the restore is gone.", window, cx);
        }
        self.switch_workspace(&kept, window, cx);
        if let Err(e) = self.store.delete_workspace(&restored) {
            self.notify_error(format!("Couldn't remove the restored workspace: {e}"), window, cx);
        }
        window.push_notification(Notification::info("Restore undone."), cx);
    }

    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.close_dialog(cx);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .confirm()
                .title("Erase all local data?")
                .description(
                    "Every collection, request, environment and history entry on this device is deleted. This cannot be undone.",
                )
                .ok_text("Erase everything")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let _ = this.update(cx, |wb, cx| wb.reset_data(window, cx));
                    true
                })
        });
    }

    fn reset_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fresh = self.store.reset(&[THEME_SETTING]).and_then(|_| self.store.ensure_workspace());
        match fresh {
            Ok(ws) => {
                self.onboarding = super::onboarding::Onboarding::load(&self.store, &ws.id);
                self.switch_workspace(&ws.id, window, cx);
                window.push_notification(Notification::info("Local data erased. This is a fresh workspace."), cx);
            }
            Err(e) => self.notify_error(format!("Couldn't erase local data: {e}"), window, cx),
        }
    }

    pub(super) fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let storage = Store::default_path().display().to_string();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(wb) = this.upgrade() else { return dialog };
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
            let section = |label: &'static str| v_flex().gap_1().child(div().text_xs().text_color(muted).child(label));
            let row = |k: &'static str, v: String| {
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
            let opens = |label: &'static str, value: String, id: &'static str, f: fn(&mut Workbench, &mut Window, &mut Context<Workbench>)| {
                h_flex()
                    .justify_between()
                    .gap_4()
                    .py_1()
                    .border_b_1()
                    .border_color(border)
                    .text_sm()
                    .child(div().flex_none().text_color(muted).child(label))
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_2()
                            .child(div().min_w_0().truncate().child(value))
                            .child(Button::new(id).outline().xsmall().label("Change").on_click(on_wb(f))),
                    )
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

            dialog.title("Settings").w(px(480.)).child(
                v_flex()
                    .gap_5()
                    .child(section("Appearance").child(picker.w_full()))
                    .child(
                        section("Workspace")
                            .child(row("Name", name))
                            .child(row("Collections", collections.to_string()))
                            .child(row("Requests", requests.to_string()))
                            .child(row("Environments", environments.to_string())),
                    )
                    .child(
                        section("Network")
                            .child(opens("Proxy", proxy, "settings-proxy", |wb, window, cx| wb.show_proxy(window, cx)))
                            .child(opens("Client certificates", certs, "settings-certs", |wb, window, cx| {
                                wb.show_certs(window, cx)
                            })),
                    )
                    .child(
                        section("Platform")
                            .child(row("Storage", storage.clone()))
                            .child(row("OS modifier", modifier.into())),
                    )
                    .child(
                        section("Backup and restore")
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("settings-export")
                                            .outline()
                                            .small()
                                            .label("Export workspace backup")
                                            .on_click(on_wb(|wb, window, cx| wb.export(window, cx))),
                                    )
                                    .child(
                                        Button::new("settings-restore")
                                            .outline()
                                            .small()
                                            .label("Restore workspace backup")
                                            .on_click(on_wb(|wb, window, cx| wb.confirm_restore(window, cx))),
                                    )
                                    .when(can_undo, |el| {
                                        el.child(
                                            Button::new("settings-undo-restore")
                                                .ghost()
                                                .small()
                                                .label("Undo last restore")
                                                .on_click(on_wb(|wb, window, cx| wb.undo_restore(window, cx))),
                                        )
                                    }),
                            )
                            .child(div().text_xs().text_color(muted).child(
                                "Export saves a backup file, leaving out tokens, passwords and keys typed into requests. \
                                 Restore replaces this workspace, history included, and keeps it so you can undo.",
                            )),
                    )
                    .child(
                        section("Danger zone").child(
                            h_flex().child(
                                Button::new("settings-reset")
                                    .danger()
                                    .small()
                                    .label("Erase all local data")
                                    .on_click(on_wb(|wb, window, cx| wb.confirm_reset(window, cx))),
                            ),
                        ),
                    ),
            )
        });
    }
}
