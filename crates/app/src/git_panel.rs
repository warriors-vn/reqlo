//! Git for a collection synced to a folder: what changed there, and
//! commit, pull and push without leaving Reqlo.

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::git_cli::{self, ChangeKind, Status};
use reqlo_core::git_diff::{self, FileDiff, State};
use rust_i18n::t;

/// The most changed files listed; the rest are counted.
const SHOWN: usize = 40;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Init,
    Commit,
    Pull,
    Push,
}

/// A pull brought the folder new files: the collection should take them.
pub struct Pulled(pub PathBuf);

impl EventEmitter<Pulled> for GitPanel {}

pub struct GitPanel {
    dir: Option<PathBuf>,
    status: Option<Result<Status, String>>,
    message: Entity<InputState>,
    busy: Option<Action>,
    /// What the last action did: (worked, text).
    said: Option<(bool, String)>,
    /// The file whose changes are shown, and them once read.
    open: Option<(String, Option<Result<FileDiff, String>>)>,
    /// Bumped on each refresh, so a slow answer for an older folder is dropped.
    asked: u64,
    _subscription: Subscription,
}

impl GitPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| InputState::new(window, cx).placeholder(t!("git.message").into_owned()));
        let subscription = cx.subscribe(&message, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            dir: None,
            status: None,
            message,
            busy: None,
            said: None,
            open: None,
            asked: 0,
            _subscription: subscription,
        }
    }

    /// Shows the folder `dir`, or nothing.
    pub fn set_dir(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.dir != dir {
            self.dir = dir;
            self.status = None;
            self.said = None;
            self.open = None;
        }
        self.refresh(cx);
    }

    pub fn dir(&self) -> Option<&PathBuf> {
        self.dir.as_ref()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else { return };
        self.asked += 1;
        let asked = self.asked;
        let task = cx.background_spawn(async move { git_cli::status(&dir) });
        cx.spawn(async move |this, cx| {
            let status = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    this.status = Some(status);
                    // The open file's changes are read again, or closed if it has none now.
                    match this.open.as_ref().map(|(p, _)| p.clone()) {
                        Some(path) if this.repo().is_some_and(|r| r.changes.iter().any(|c| c.path == path)) => {
                            this.show(path, cx)
                        }
                        _ => this.open = None,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else { return };
        if self.busy.is_some() {
            return;
        }
        let message = self.message.read(cx).value().to_string();
        let has_upstream = self.repo().is_some_and(|r| r.upstream.is_some());
        self.busy = Some(action);
        self.said = None;
        let task = cx.background_spawn(async move {
            match action {
                Action::Init => git_cli::init(&dir).map(|_| t!("git.inited").into_owned()),
                Action::Commit => git_cli::commit(&dir, &message),
                Action::Pull => git_cli::pull(&dir),
                Action::Push => git_cli::push(&dir, has_upstream).map(|_| t!("git.pushed").into_owned()),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                if action == Action::Commit && result.is_ok() {
                    this.message.update(cx, |s, cx| s.set_value("", window, cx));
                }
                if action == Action::Pull
                    && result.is_ok()
                    && let Some(dir) = this.dir.clone()
                {
                    cx.emit(Pulled(dir));
                }
                this.said = Some(match result {
                    Ok(text) => (true, text),
                    Err(text) => (false, text),
                });
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens the changes of `path`, or closes them if they're open.
    fn toggle(&mut self, path: String, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|(p, _)| *p == path) {
            self.open = None;
            return cx.notify();
        }
        self.show(path, cx);
    }

    fn show(&mut self, path: String, cx: &mut Context<Self>) {
        let (Some(dir), Some(repo)) = (self.dir.clone(), self.repo()) else { return };
        let changes = repo.changes.clone();
        if self.open.as_ref().is_none_or(|(p, _)| *p != path) {
            self.open = Some((path.clone(), None));
        }
        let task = cx.background_spawn({
            let path = path.clone();
            async move { git_diff::diff(&dir, &path, &changes) }
        });
        cx.spawn(async move |this, cx| {
            let diff = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some((p, d)) = &mut this.open
                    && *p == path
                {
                    *d = Some(diff);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn repo(&self) -> Option<&git_cli::Repo> {
        self.status.as_ref()?.as_ref().ok()?.repo.as_ref()
    }
}

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, success, danger, warning, border) =
            (theme.muted_foreground, theme.success, theme.danger, theme.warning, theme.border);
        let (selected, hover) = (theme.accent, theme.muted);
        let busy = self.busy;
        let said = self.said.clone().map(|(ok, text)| {
            div().text_xs().text_color(if ok { success } else { danger }).whitespace_normal().child(text)
        });
        let body = match &self.status {
            None => div().text_sm().text_color(muted).child(t!("git.reading").into_owned()).into_any_element(),
            Some(Err(e)) => div().text_sm().text_color(danger).child(e.clone()).into_any_element(),
            Some(Ok(Status { repo: None })) => h_flex()
                .gap_2()
                .child(div().text_sm().text_color(muted).child(t!("git.no_repo").into_owned()))
                .child(
                    Button::new("git-init")
                        .small()
                        .label(t!("git.init").into_owned())
                        .loading(busy == Some(Action::Init))
                        .on_click(cx.listener(|this, _, window, cx| this.act(Action::Init, window, cx))),
                )
                .into_any_element(),
            Some(Ok(Status { repo: Some(repo) })) => {
                let can_commit = !repo.changes.is_empty() && !self.message.read(cx).value().trim().is_empty();
                let track = match (&repo.upstream, repo.ahead, repo.behind) {
                    (None, _, _) => t!("git.no_upstream").into_owned(),
                    (Some(up), 0, 0) => t!("git.even", upstream = up).into_owned(),
                    (Some(up), a, b) => t!("git.ab", upstream = up, ahead = a, behind = b).into_owned(),
                };
                let more = repo.changes.len().saturating_sub(SHOWN);
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(repo.branch.clone()))
                            .child(div().text_xs().text_color(muted).child(track)),
                    )
                    .child(match repo.changes.is_empty() {
                        true => {
                            div().text_sm().text_color(muted).child(t!("git.clean").into_owned()).into_any_element()
                        }
                        false => v_flex()
                            .id("git-changes")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .border_1()
                            .border_color(border)
                            .rounded_md()
                            .p_1()
                            .children(repo.changes.iter().take(SHOWN).enumerate().map(|(i, c)| {
                                let color = match c.kind {
                                    ChangeKind::Added => success,
                                    ChangeKind::Deleted | ChangeKind::Conflicted => danger,
                                    ChangeKind::Modified | ChangeKind::Renamed => warning,
                                };
                                let path = c.path.clone();
                                let open = self.open.as_ref().is_some_and(|(p, _)| *p == c.path);
                                h_flex()
                                    .id(("git-change", i))
                                    .gap_2()
                                    .px_1()
                                    .rounded_sm()
                                    .text_xs()
                                    .cursor_pointer()
                                    .when(open, |el| el.bg(selected))
                                    .hover(|el| el.bg(hover))
                                    .child(div().w(px(14.)).text_color(color).child(c.kind.letter()))
                                    .child(div().font_family("monospace").child(c.path.clone()))
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(path.clone(), cx)))
                            }))
                            .when(more > 0, |el| {
                                el.child(div().text_xs().text_color(muted).child(t!("git.more", n = more).into_owned()))
                            })
                            .into_any_element(),
                    })
                    .when(self.open.is_none() && !repo.changes.is_empty(), |el| {
                        el.child(div().text_xs().text_color(muted).child(t!("git.hint").into_owned()))
                    })
                    .when_some(self.open.as_ref(), |el, (path, diff)| el.child(render_diff(path, diff.as_ref(), cx)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().max_w(px(420.)).child(Input::new(&self.message).small()))
                            .child(
                                Button::new("git-commit")
                                    .small()
                                    .primary()
                                    .icon(IconName::Check)
                                    .label(t!("git.commit").into_owned())
                                    .disabled(!can_commit || busy.is_some())
                                    .loading(busy == Some(Action::Commit))
                                    .on_click(cx.listener(|this, _, window, cx| this.act(Action::Commit, window, cx))),
                            )
                            .child(
                                Button::new("git-pull")
                                    .small()
                                    .icon(IconName::ArrowDown)
                                    .label(t!("git.pull").into_owned())
                                    .disabled(busy.is_some() || repo.upstream.is_none())
                                    .loading(busy == Some(Action::Pull))
                                    .on_click(cx.listener(|this, _, window, cx| this.act(Action::Pull, window, cx))),
                            )
                            .child(
                                Button::new("git-push")
                                    .small()
                                    .icon(IconName::ArrowUp)
                                    .label(t!("git.push").into_owned())
                                    .disabled(busy.is_some())
                                    .loading(busy == Some(Action::Push))
                                    .on_click(cx.listener(|this, _, window, cx| this.act(Action::Push, window, cx))),
                            ),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .when_some(self.dir.as_ref(), |el, dir| {
                        el.child(div().text_xs().text_color(muted).child(dir.display().to_string()))
                    })
                    .child(
                        Button::new("git-refresh")
                            .ghost()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .tooltip(t!("git.refresh").into_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(body)
            .children(said)
    }
}

/// The changes of one file: field by field, old value struck through.
pub(crate) fn render_diff(path: &str, diff: Option<&Result<FileDiff, String>>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, success, danger, border) = (theme.muted_foreground, theme.success, theme.danger, theme.border);
    let note = |text: String| div().text_xs().text_color(muted).child(text);
    let side = |text: &str, added: bool| {
        div()
            .px_1()
            .rounded_sm()
            .font_family("monospace")
            .whitespace_normal()
            .text_color(if added { success } else { danger })
            .bg(if added { success } else { danger }.opacity(0.08))
            .when(text.is_empty(), |el| el.text_color(muted).child(t!("git.empty").into_owned()))
            .when(!text.is_empty(), |el| el.child(text.to_owned()))
    };
    let body = match diff {
        None => note(t!("git.reading_diff").into_owned()).into_any_element(),
        Some(Err(e)) => div().text_xs().text_color(danger).child(e.clone()).into_any_element(),
        Some(Ok(d)) => {
            let renamed = d.renamed_from.clone().map(|from| note(t!("git.renamed", from = from).into_owned()));
            let renamed_to = d.renamed_to.clone().map(|to| note(t!("git.renamed_to", to = to).into_owned()));
            let state = match &d.state {
                State::New => note(t!("git.new_file").into_owned()).into_any_element(),
                State::Deleted => note(t!("git.deleted_file").into_owned()).into_any_element(),
                State::Fields { fields, .. } if fields.is_empty() => {
                    note(t!("git.no_field_changes").into_owned()).into_any_element()
                }
                State::Fields { fields, more } => v_flex()
                    .gap_1()
                    .children(fields.iter().map(|f| {
                        let values = match &f.lines {
                            Some(lines) => v_flex()
                                .children(lines.iter().map(|l| match l.right_line {
                                    Some(_) => side(&format!("+ {}", l.right), true),
                                    None => side(&format!("- {}", l.left), false),
                                }))
                                .into_any_element(),
                            None => v_flex()
                                .children(
                                    f.before
                                        .as_deref()
                                        .map(|v| side(v, false).when(!v.is_empty(), |el| el.line_through())),
                                )
                                .children(f.after.as_deref().map(|v| side(v, true)))
                                .into_any_element(),
                        };
                        h_flex()
                            .items_start()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .w(px(180.))
                                    .flex_none()
                                    .font_family("monospace")
                                    .text_color(muted)
                                    .child(f.path.clone()),
                            )
                            .child(div().flex_1().min_w_0().child(values))
                    }))
                    .when(*more > 0, |el| el.child(note(t!("git.more_fields", n = more).into_owned())))
                    .into_any_element(),
                State::Lines(lines) => v_flex()
                    .text_xs()
                    .children(lines.iter().map(|l| match l.right_line {
                        Some(_) => side(&format!("+ {}", l.right), true),
                        None => side(&format!("- {}", l.left), false),
                    }))
                    .into_any_element(),
            };
            v_flex().gap_1().children(renamed).children(renamed_to).child(state).into_any_element()
        }
    };
    v_flex()
        .id("git-diff")
        .max_h(px(320.))
        .overflow_y_scroll()
        .gap_1()
        .p_2()
        .border_1()
        .border_color(border)
        .rounded_md()
        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(path.to_owned()))
        .child(body)
        .into_any_element()
}
