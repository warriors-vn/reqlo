//! The commits that changed one request's file in its synced folder: what
//! each would change if brought back, and bringing one back.

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::git_cli::{self, Commit};
use reqlo_core::git_diff::{self, FileDiff};
use rust_i18n::t;

/// The most commits listed.
const LIMIT: usize = 50;

/// Bring back the request as this file says.
pub struct Restore {
    pub text: String,
    pub short: String,
}

impl EventEmitter<Restore> for GitHistory {}

/// An old version's file, and the changes bringing it back makes.
type Read = Result<(String, FileDiff), String>;

pub struct GitHistory {
    dir: PathBuf,
    /// The request's file as it is now.
    current: String,
    commits: Option<Result<Vec<Commit>, String>>,
    /// The open commit, and its file and the changes bringing it back makes.
    open: Option<(usize, Option<Read>)>,
}

impl GitHistory {
    pub fn new(dir: PathBuf, path: String, current: String, cx: &mut Context<Self>) -> Self {
        let task = cx.background_spawn({
            let (dir, path) = (dir.clone(), path.clone());
            async move { git_cli::log(&dir, &path, LIMIT) }
        });
        cx.spawn(async move |this, cx| {
            let commits = task.await;
            let _ = this.update(cx, |this, cx| {
                this.commits = Some(commits);
                cx.notify();
            });
        })
        .detach();
        Self { dir, current, commits: None, open: None }
    }

    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|(at, _)| *at == i) {
            self.open = None;
            return cx.notify();
        }
        let Some(Ok(commits)) = &self.commits else { return };
        let Some(c) = commits.get(i).cloned() else { return };
        self.open = Some((i, None));
        let (dir, current) = (self.dir.clone(), self.current.clone());
        let task = cx.background_spawn(async move {
            let text = git_cli::file_at(&dir, &c.hash, &c.path)?;
            let state = git_diff::compare(&current, &text);
            Ok((text, FileDiff { renamed_from: None, renamed_to: None, state }))
        });
        cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some((at, d)) = &mut this.open
                    && *at == i
                {
                    *d = Some(read);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for GitHistory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, border, selected, hover) =
            (theme.muted_foreground, theme.danger, theme.border, theme.accent, theme.muted);
        let note = |text: String| div().text_sm().text_color(muted).child(text);
        let commits = match &self.commits {
            None => return v_flex().child(note(t!("git.reading").into_owned())).into_any_element(),
            Some(Err(e)) => {
                return v_flex().child(div().text_sm().text_color(danger).child(e.clone())).into_any_element();
            }
            Some(Ok(c)) if c.is_empty() => {
                return v_flex().child(note(t!("git.history_none").into_owned())).into_any_element();
            }
            Some(Ok(c)) => c.clone(),
        };
        let open = self.open.clone();
        v_flex()
            .id("git-history")
            .max_h(px(520.))
            .overflow_y_scroll()
            .gap_1()
            .child(note(t!("git.history_hint").into_owned()))
            .children(commits.into_iter().enumerate().map(|(i, c)| {
                let this_open = open.as_ref().filter(|(at, _)| *at == i);
                let when = jiff::Timestamp::from_second(c.when)
                    .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                let row = h_flex()
                    .id(("git-commit", i))
                    .gap_2()
                    .px_1()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .cursor_pointer()
                    .when(this_open.is_some(), |el| el.bg(selected))
                    .hover(|el| el.bg(hover))
                    .child(div().font_family("monospace").text_color(muted).child(c.short.clone()))
                    .child(div().flex_1().min_w_0().truncate().child(c.subject.clone()))
                    .child(div().text_color(muted).child(format!("{} · {when}", c.author)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(i, cx)));
                let detail = this_open.map(|(_, read)| {
                    let diff = match read {
                        None => None,
                        Some(Ok((_, d))) => Some(Ok(d.clone())),
                        Some(Err(e)) => Some(Err(e.clone())),
                    };
                    let restore = match read {
                        Some(Ok((text, d))) if !d.is_same() => {
                            let (text, short) = (text.clone(), c.short.clone());
                            Some(
                                Button::new(("git-restore", i))
                                    .small()
                                    .primary()
                                    .label(t!("git.restore", short = c.short).into_owned())
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(Restore { text: text.clone(), short: short.clone() })
                                    })),
                            )
                        }
                        _ => None,
                    };
                    v_flex()
                        .gap_1()
                        .pl_4()
                        .pb_2()
                        .child(crate::git_panel::render_diff(&t!("git.restore_changes"), diff.as_ref(), cx))
                        .children(restore)
                });
                v_flex().border_b_1().border_color(border).child(row).children(detail)
            }))
            .into_any_element()
    }
}
