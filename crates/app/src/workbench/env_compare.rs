//! Two environments side by side: the variables only one has, and the ones
//! whose values differ. Opened from an environment's page.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::compare::{self, VariableDiff};
use reqlo_core::model::{Kv, merge_variables, new_id, now_ms};
use rust_i18n::t;

use super::{Main, Workbench};

/// What the environment is compared with.
#[derive(Clone, PartialEq)]
enum Other {
    Environment(String),
    Globals,
}

const NAME_W: f32 = 180.;

impl Workbench {
    pub(super) fn env_compare_button(&self, env_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let id = env_id.to_owned();
        let others: Vec<(String, String)> =
            self.data.environments.iter().filter(|e| e.id != env_id).map(|e| (e.id.clone(), e.name.clone())).collect();
        Button::new("settings-compare-env")
            .small()
            .icon(crate::assets::Ph::GitDiff)
            .label(t!("common.compare").into_owned())
            .tooltip(t!("envcompare.hint").into_owned())
            .dropdown_menu(move |mut menu, _, _| {
                let item = |label: String, other: Other| {
                    let (this, id) = (this.clone(), id.clone());
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.show_env_compare(&id, other.clone(), window, cx));
                    })
                };
                for (other, name) in &others {
                    menu = menu.item(item(name.clone(), Other::Environment(other.clone())));
                }
                menu.separator().item(item("Globals".into(), Other::Globals))
            })
            .into_any_element()
    }

    fn other_variables(&self, other: &Other) -> Option<(String, Vec<Kv>)> {
        match other {
            Other::Environment(id) => {
                self.data.environments.iter().find(|e| &e.id == id).map(|e| (e.name.clone(), e.variables.clone()))
            }
            Other::Globals => Some(("Globals".into(), self.data.workspace.globals.clone())),
        }
    }

    fn show_env_compare(&mut self, env_id: &str, other: Other, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env) = self.data.environments.iter().find(|e| e.id == env_id) else { return };
        let Some((other_name, other_vars)) = self.other_variables(&other) else { return };
        let (diffs, same) = compare::variables(&env.variables, &other_vars);
        let missing: Vec<Kv> = diffs.iter().filter(|d| d.right.is_none()).filter_map(|d| d.left.clone()).collect();
        let view = cx.new(|_| EnvCompare {
            left: env.name.clone(),
            right: other_name.clone(),
            diffs,
            same,
            copy: missing.len(),
        });
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let (this, other, missing) = (this.clone(), other.clone(), missing.clone());
            let n = missing.len();
            let footer = DialogFooter::new()
                .child(DialogClose::new().trigger(|b| b.outline().small().label(t!("common.close").into_owned())));
            let footer = if n == 0 {
                footer
            } else {
                footer.child(
                    DialogAction::new().child(
                        Button::new("env-compare-copy")
                            .primary()
                            .small()
                            .label(format!("Copy {n} missing to “{other_name}”")),
                    ),
                )
            };
            dialog.title(t!("envcompare.title").into_owned()).w(px(760.)).child(view.clone()).footer(footer).on_ok(
                move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.copy_missing(&other, &missing, window, cx));
                    true
                },
            )
        });
    }

    /// Adds `missing` to the other side, values and all, as new rows.
    fn copy_missing(&mut self, other: &Other, missing: &[Kv], window: &mut Window, cx: &mut Context<Self>) {
        let incoming: Vec<Kv> = missing.iter().map(|kv| Kv { id: new_id(), ..kv.clone() }).collect();
        let (name, added) = match other {
            Other::Environment(id) => {
                let Some(env) = self.data.environments.iter_mut().find(|e| &e.id == id) else { return };
                let (added, _) = merge_variables(&mut env.variables, &incoming);
                let env = env.clone();
                self.persist(&env, window, cx);
                (env.name, added)
            }
            Other::Globals => {
                let (added, _) = merge_variables(&mut self.data.workspace.globals, &incoming);
                self.data.workspace.updated_at = now_ms();
                let ws = self.data.workspace.clone();
                self.persist(&ws, window, cx);
                ("Globals".to_owned(), added)
            }
        };
        self.reload(window, cx);
        if *other == Other::Globals && self.main == Main::Globals {
            self.open(Main::Globals, window, cx);
        }
        let plural = if added == 1 { "" } else { "s" };
        window.push_notification(Notification::success(format!("Copied {added} variable{plural} to “{name}”.")), cx);
    }
}

struct EnvCompare {
    left: String,
    right: String,
    diffs: Vec<VariableDiff>,
    same: usize,
    copy: usize,
}

/// A variable's value as the table shows it: secrets masked, off ones said.
fn shown(kv: Option<&Kv>) -> (String, bool) {
    match kv {
        None => ("—".into(), true),
        Some(kv) => {
            let value = if kv.secret == Some(true) && !kv.value.is_empty() {
                "••••••".to_owned()
            } else if kv.value.is_empty() {
                "(empty)".to_owned()
            } else {
                kv.value.clone()
            };
            if kv.enabled { (value, false) } else { (format!("{value} (off)"), true) }
        }
    }
}

impl Render for EnvCompare {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let (left_tint, right_tint) = (theme.warning.opacity(0.1), theme.info.opacity(0.1));
        let mono = theme.mono_font_family.clone();
        let cell = |text: String, dim: bool, tint: Hsla| {
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(tint)
                .text_xs()
                .font_family(mono.clone())
                .when(dim, |d| d.text_color(muted))
                .child(text)
        };
        let n = self.diffs.len();
        let summary = match (n, self.same) {
            (0, 0) => t!("envcompare.none").into_owned().to_owned(),
            (0, same) => format!("All {same} variable{} are the same.", if same == 1 { "" } else { "s" }),
            (n, same) => format!(
                "{n} variable{} differ; {same} {} the same.",
                if n == 1 { "" } else { "s" },
                if same == 1 { "is" } else { "are" }
            ),
        };
        let note = (self.copy > 0).then(|| {
            let text = if self.copy == 1 {
                format!("1 is only in “{}”: copy it over with its value.", self.left)
            } else {
                format!("{} are only in “{}”: copy them over with their values.", self.copy, self.left)
            };
            div().text_xs().text_color(muted).child(text)
        });
        let header = h_flex()
            .gap_2()
            .text_xs()
            .text_color(muted)
            .child(div().w(px(NAME_W)).flex_none().child(t!("envcompare.variable").into_owned()))
            .child(div().flex_1().px_2().truncate().child(self.left.clone()))
            .child(div().flex_1().px_2().truncate().child(self.right.clone()));
        let rows = self.diffs.iter().map(|d| {
            let (l, l_dim) = shown(d.left.as_ref());
            let (r, r_dim) = shown(d.right.as_ref());
            h_flex()
                .gap_2()
                .items_start()
                .child(
                    div()
                        .w(px(NAME_W))
                        .flex_none()
                        .py_1()
                        .text_xs()
                        .font_family(mono.clone())
                        .truncate()
                        .child(d.key.clone()),
                )
                .child(cell(l, l_dim, left_tint))
                .child(cell(r, r_dim, right_tint))
        });
        v_flex()
            .gap_2()
            .child(h_flex().gap_1().text_xs().text_color(muted).child(IconName::Info).child(summary))
            .children(note)
            .when(n > 0, |el| {
                el.child(
                    v_flex()
                        .id("env-compare")
                        .max_h(px(460.))
                        .overflow_y_scroll()
                        .gap_1()
                        .pt_1()
                        .border_t_1()
                        .border_color(border)
                        .child(header)
                        .children(rows),
                )
            })
    }
}
