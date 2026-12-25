//! The settings dialog: appearance, what the workspace holds, where it is
//! kept, and a backup.

use gpui_kit::component::button::{Button, ButtonGroup};
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_store::Store;

use super::Workbench;

const THEME_SETTING: &str = "theme";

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
    fn set_appearance(&mut self, appearance: Appearance, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let storage = Store::default_path().display().to_string();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(wb) = this.upgrade() else { return dialog };
            let (appearance, name, collections, requests, environments) = {
                let wb = wb.read(cx);
                (
                    wb.appearance,
                    wb.data.workspace.name.clone(),
                    wb.data.collections.len(),
                    wb.data.requests.len(),
                    wb.data.environments.len(),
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
                        section("Platform")
                            .child(row("Storage", storage.clone()))
                            .child(row("OS modifier", modifier.into())),
                    )
                    .child(section("Backup").child(h_flex().gap_2().child(
                        Button::new("settings-export").outline().small().label("Export workspace backup").on_click({
                            let wb = wb.downgrade();
                            move |_, window, cx| {
                                let _ = wb.update(cx, |wb, cx| wb.export(window, cx));
                            }
                        }),
                    ))),
            )
        });
    }
}
