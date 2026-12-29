//! Two picked executions side by side, older on the left.

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::compare::{self, Body, Section};
use reqlo_core::model::HistoryEntry;

use super::local_time;

const LABEL_W: f32 = 132.;

/// The comparison, scrollable, for the right pane.
pub(super) fn render(left: &HistoryEntry, right: &HistoryEntry, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let sections = compare::sections(left, right, local_time);
    let changed: usize = sections.iter().map(changes).sum();
    let side = |tag: &'static str, e: &HistoryEntry| {
        v_flex()
            .flex_1()
            .min_w_0()
            .child(div().text_xs().text_color(theme.muted_foreground).child(tag))
            .child(div().text_sm().truncate().child(local_time(e.executed_at)))
    };
    v_flex()
        .id("history-compare")
        .size_full()
        .overflow_y_scroll()
        .p_3()
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Execution compare"))
                .child(div().text_xs().text_color(theme.muted_foreground).child(if changed == 0 {
                    "These two executions match.".to_string()
                } else {
                    format!("{changed} difference{} between these two executions.", if changed == 1 { "" } else { "s" })
                }))
                .child(
                    h_flex()
                        .pt_1()
                        .gap_2()
                        .child(div().w(px(LABEL_W)).flex_none())
                        .child(side("A · older", left))
                        .child(side("B · newer", right)),
                ),
        )
        .children(sections.iter().map(|s| section(s, cx)))
        .into_any_element()
}

pub(crate) fn changes(s: &Section) -> usize {
    match &s.body {
        Body::Rows(rows) => rows.iter().filter(|r| r.changed).count(),
        Body::Keys { entries, .. } => entries.len(),
        Body::Lines { entries, .. } => entries.len(),
    }
}

pub(crate) fn section(s: &Section, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let (left_tint, right_tint) = (theme.warning.opacity(0.1), theme.info.opacity(0.1));
    let mono = theme.mono_font_family.clone();
    let cell = |text: String, tint: Option<Hsla>| {
        div().flex_1().min_w_0().px_2().py_1().rounded_sm().text_xs().when_some(tint, |el, t| el.bg(t)).child(text)
    };
    let line =
        |label: AnyElement, l: AnyElement, r: AnyElement| h_flex().gap_2().items_start().child(label).child(l).child(r);
    let label =
        |text: String| div().w(px(LABEL_W)).flex_none().py_1().text_xs().text_color(muted).truncate().child(text);
    let empty_note = |text: &str| div().text_xs().text_color(muted).child(text.to_owned()).into_any_element();

    let rows: Vec<AnyElement> = match &s.body {
        Body::Rows(rows) => rows
            .iter()
            .map(|r| {
                let tint = |t| r.changed.then_some(t);
                line(
                    label(r.label.to_owned()).into_any_element(),
                    cell(r.left.clone(), tint(left_tint)).into_any_element(),
                    cell(r.right.clone(), tint(right_tint)).into_any_element(),
                )
                .into_any_element()
            })
            .collect(),
        Body::Keys { entries, empty } if entries.is_empty() => vec![empty_note(empty)],
        Body::Keys { entries, .. } => entries
            .iter()
            .map(|e| {
                line(
                    label(e.key.clone()).font_family(mono.clone()).into_any_element(),
                    cell(e.left.clone(), Some(left_tint)).font_family(mono.clone()).into_any_element(),
                    cell(e.right.clone(), Some(right_tint)).font_family(mono.clone()).into_any_element(),
                )
                .into_any_element()
            })
            .collect(),
        Body::Lines { entries, empty } if entries.is_empty() => vec![empty_note(empty)],
        Body::Lines { entries, .. } => entries
            .iter()
            .map(|d| {
                let number = |n: Option<usize>| n.map(|n| n.to_string()).unwrap_or_default();
                let side = |n: Option<usize>, text: &str, tint| {
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .when(n.is_some(), |el| el.bg(tint))
                        .rounded_sm()
                        .font_family(mono.clone())
                        .text_xs()
                        .child(div().w(px(32.)).flex_none().px_1().py_1().text_color(muted).child(number(n)))
                        .child(div().flex_1().min_w_0().py_1().pr_2().child(text.to_owned()))
                        .into_any_element()
                };
                line(
                    div().w(px(LABEL_W)).flex_none().into_any_element(),
                    side(d.left_line, &d.left, left_tint),
                    side(d.right_line, &d.right, right_tint),
                )
                .into_any_element()
            })
            .collect(),
    };
    v_flex()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .gap_2()
                .pb_1()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(s.title))
                .when(changes(s) > 0, |el| {
                    el.child(div().text_xs().text_color(theme.warning).child(format!("{} changed", changes(s))))
                }),
        )
        .when_some(s.note, |el, note| el.child(div().text_xs().text_color(muted).pb_1().child(note)))
        .children(rows)
        .into_any_element()
}
