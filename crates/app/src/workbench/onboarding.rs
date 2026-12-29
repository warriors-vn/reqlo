//! The getting-started checklist at the top of the sidebar: four first steps,
//! ticked off as they happen, gone once they are all done or dismissed.

use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Sizable, WindowExt as _,
    button::{Button, ButtonVariants},
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_store::Store;
use rust_i18n::t;

use crate::assets::Ph;

use super::{Main, Workbench, settings};

const DISMISSED: &str = "onboarding.dismissed";
const PALETTE: &str = "onboarding.palette";

#[derive(Clone, Copy, Default)]
pub(super) struct Onboarding {
    dismissed: bool,
    sent: bool,
    palette: bool,
}

#[derive(Clone, Copy)]
enum Step {
    Create,
    Send,
    Palette,
    Theme,
}

impl Step {
    const ALL: [Self; 4] = [Self::Create, Self::Send, Self::Palette, Self::Theme];

    fn label(self) -> String {
        match self {
            Self::Create => t!("onboarding.create").into_owned(),
            Self::Send => t!("onboarding.send").into_owned(),
            Self::Palette => t!("onboarding.palette").into_owned(),
            Self::Theme => t!("onboarding.theme").into_owned(),
        }
    }
}

impl Onboarding {
    pub(super) fn load(store: &Store, workspace_id: &str) -> Self {
        let flag = |key| store.setting(key).ok().flatten().is_some_and(|v| v == "1");
        Self {
            dismissed: flag(DISMISSED),
            sent: store.history(workspace_id, 1).is_ok_and(|h| !h.is_empty()),
            palette: flag(PALETTE),
        }
    }
}

impl Workbench {
    fn step_done(&self, step: Step) -> bool {
        match step {
            Step::Create => !self.data.requests.is_empty(),
            Step::Send => self.onboarding.sent,
            Step::Palette => self.onboarding.palette,
            Step::Theme => self.appearance != settings::Appearance::System,
        }
    }

    fn onboarding_complete(&self) -> bool {
        Step::ALL.into_iter().all(|s| self.step_done(s))
    }

    pub(super) fn note_sent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.sent = true;
        self.check_onboarding(window, cx);
    }

    pub(super) fn note_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.onboarding.palette {
            self.onboarding.palette = true;
            let _ = self.store.set_setting(PALETTE, Some("1"));
        }
        self.check_onboarding(window, cx);
    }

    /// Celebrates the last step once, then puts the checklist away for good.
    pub(super) fn check_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.dismissed || !self.onboarding_complete() {
            return;
        }
        self.dismiss_onboarding(cx);
        window.push_notification(Notification::success(t!("onboarding.done").into_owned()), cx);
    }

    fn dismiss_onboarding(&mut self, cx: &mut Context<Self>) {
        self.onboarding.dismissed = true;
        let _ = self.store.set_setting(DISMISSED, Some("1"));
        cx.notify();
    }

    fn run_step(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        match step {
            Step::Create => self.new_request(None, None, window, cx),
            Step::Send => {
                if let Some(id) = self.data.requests.first().map(|r| r.id.clone()) {
                    self.open(Main::Request(id), window, cx);
                }
            }
            Step::Palette => self.show_palette(window, cx),
            Step::Theme => {
                let dark = cx.theme().mode.is_dark();
                let next = if dark { settings::Appearance::Light } else { settings::Appearance::Dark };
                self.set_appearance(next, window, cx);
                self.check_onboarding(window, cx);
            }
        }
    }

    pub(super) fn render_onboarding(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.onboarding.dismissed {
            return None;
        }
        let steps: Vec<(Step, bool)> = Step::ALL.into_iter().map(|s| (s, self.step_done(s))).collect();
        let done = steps.iter().filter(|(_, d)| *d).count();
        let rows: Vec<AnyElement> = steps
            .into_iter()
            .enumerate()
            .map(|(i, (step, done))| {
                let theme = cx.theme();
                let (icon, color) = if done {
                    (Icon::new(IconName::CircleCheck), theme.primary)
                } else {
                    (Icon::new(Ph::Circle), theme.muted_foreground.opacity(0.5))
                };
                h_flex()
                    .id(("onboarding-step", i))
                    .gap_1p5()
                    .px_1()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .child(icon.xsmall().text_color(color))
                    .child(
                        div().when(done, |d| d.line_through().text_color(theme.muted_foreground)).child(step.label()),
                    )
                    .when(!done, |row| {
                        let hover = theme.sidebar_accent;
                        row.cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(move |this, _, window, cx| this.run_step(step, window, cx)))
                    })
                    .into_any_element()
            })
            .collect();
        let theme = cx.theme();
        Some(
            v_flex()
                .mx_2()
                .mt_2()
                .p_2()
                .gap_0p5()
                .rounded_lg()
                .border_1()
                .border_color(theme.sidebar_border)
                .bg(theme.background.opacity(0.6))
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.muted_foreground)
                                .child(t!("onboarding.title").into_owned()),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{done}/{}", Step::ALL.len())),
                                )
                                .child(
                                    Button::new("dismiss-onboarding")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .tooltip(t!("onboarding.dismiss").into_owned())
                                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_onboarding(cx))),
                                ),
                        ),
                )
                .children(rows)
                .into_any_element(),
        )
    }
}
