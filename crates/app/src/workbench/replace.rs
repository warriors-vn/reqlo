//! Find and replace across every request in a collection or folder, opened
//! from its page: to move a host into a variable, rename a header, and so on.

use std::collections::HashSet;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::{ApiRequest, now_ms};
use reqlo_core::replace;

use super::{Main, Workbench};

impl Workbench {
    /// The requests under a collection or folder, any protocol.
    fn requests_under(&self, target: &Main) -> Vec<ApiRequest> {
        match target {
            Main::Collection(id) => {
                self.data.requests.iter().filter(|r| r.collection_id.as_deref() == Some(id)).cloned().collect()
            }
            Main::Folder(id) => {
                let mut folders = HashSet::from([id.as_str()]);
                // Folders nested under ones already in, until no more join.
                loop {
                    let before = folders.len();
                    for f in &self.data.folders {
                        if f.parent_folder_id.as_deref().is_some_and(|p| folders.contains(p)) {
                            folders.insert(f.id.as_str());
                        }
                    }
                    if folders.len() == before {
                        break;
                    }
                }
                self.data
                    .requests
                    .iter()
                    .filter(|r| r.folder_id.as_deref().is_some_and(|f| folders.contains(f)))
                    .cloned()
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn show_replace(&mut self, target: Main, window: &mut Window, cx: &mut Context<Self>) {
        let name = match &target {
            Main::Collection(id) => self.data.collections.iter().find(|c| &c.id == id).map(|c| c.name.clone()),
            Main::Folder(id) => self.data.folders.iter().find(|f| &f.id == id).map(|f| f.name.clone()),
            _ => None,
        };
        let Some(name) = name else { return };
        let form = cx.new(|cx| ReplaceForm::new(self.requests_under(&target), window, cx));
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let form = form.clone();
            let this = this.clone();
            dialog
                .title(format!("Find and replace in “{name}”"))
                .w(px(520.))
                .child(form.clone())
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.outline().small().label("Cancel")))
                        .child(
                            DialogAction::new()
                                .child(Button::new("replace-all").primary().small().label("Replace all")),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let (find, with) = form.read(cx).values(cx);
                    if form.read(cx).found(cx).0 == 0 {
                        form.update(cx, |f, cx| f.focus_find(window, cx));
                        return false;
                    }
                    let _ = this.update(cx, |this, cx| this.replace_all(&find, &with, &form, window, cx));
                    true
                })
        });
    }

    fn replace_all(
        &mut self,
        find: &str,
        with: &str,
        form: &Entity<ReplaceForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: HashSet<String> = form.read(cx).requests.iter().map(|r| r.id.clone()).collect();
        // Each changed request as it was and as it became, for the Undo.
        let mut changes: Vec<(ApiRequest, ApiRequest)> = Vec::new();
        let mut total = 0;
        let now = now_ms();
        for request in self.data.requests.iter_mut().filter(|r| ids.contains(&r.id)) {
            let before = request.clone();
            let n = replace::apply(request, find, with);
            if n > 0 {
                request.updated_at = now;
                if let Err(e) = self.store.put(&*request) {
                    window.push_notification(Notification::error(format!("Couldn't save: {e}")), cx);
                    break;
                }
                changes.push((before, request.clone()));
                total += n;
            }
        }
        self.reload(window, cx);
        let changed = changes.len();
        let message = format!(
            "Replaced {total} match{} in {changed} request{}.",
            if total == 1 { "" } else { "es" },
            if changed == 1 { "" } else { "s" }
        );
        let this = cx.entity().downgrade();
        let changes = std::rc::Rc::new(changes);
        let note = Notification::success(message).action(move |_, _, cx| {
            let (this, changes) = (this.clone(), changes.clone());
            Button::new("undo-replace").small().label("Undo").on_click(cx.listener(move |note, _, window, cx| {
                let _ = this.update(cx, |this, cx| this.undo_replace(&changes, window, cx));
                note.dismiss(window, cx);
            }))
        });
        window.push_notification(note, cx);
    }

    /// Puts requests back as they were before a replace; one edited since
    /// is left as it is now.
    fn undo_replace(&mut self, changes: &[(ApiRequest, ApiRequest)], window: &mut Window, cx: &mut Context<Self>) {
        let now = now_ms();
        let (mut restored, mut kept) = (0, 0);
        for (before, after) in changes {
            match self.data.requests.iter().find(|r| r.id == after.id) {
                Some(current) if current == after => {
                    let back = ApiRequest { updated_at: now, ..before.clone() };
                    if let Err(e) = self.store.put(&back) {
                        window.push_notification(Notification::error(format!("Couldn't save: {e}")), cx);
                        break;
                    }
                    restored += 1;
                }
                _ => kept += 1,
            }
        }
        self.reload(window, cx);
        if let Main::Request(id) = self.main.clone() {
            self.open(Main::Request(id), window, cx);
        }
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let message = match kept {
            0 => format!("Put back {restored} request{}.", plural(restored)),
            _ => format!(
                "Put back {restored} request{}; {kept} changed since then and {} kept as {}.",
                plural(restored),
                if kept == 1 { "was" } else { "were" },
                if kept == 1 { "it is" } else { "they are" }
            ),
        };
        window.push_notification(Notification::info(message), cx);
    }
}

pub(super) struct ReplaceForm {
    requests: Vec<ApiRequest>,
    find: Entity<InputState>,
    with: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl ReplaceForm {
    fn new(requests: Vec<ApiRequest>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("https://api.shop"));
        let with = cx.new(|cx| InputState::new(window, cx).placeholder("{{BASE_URL}}"));
        find.update(cx, |s, cx| s.focus(window, cx));
        let changed = |_: &mut Self, _: Entity<InputState>, e: &InputEvent, cx: &mut Context<Self>| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        };
        let subscriptions = vec![cx.subscribe(&find, changed)];
        Self { requests, find, with, _subscriptions: subscriptions }
    }

    fn values(&self, cx: &App) -> (String, String) {
        (self.find.read(cx).value().to_string(), self.with.read(cx).value().to_string())
    }

    /// How many matches, and in how many requests.
    fn found(&self, cx: &App) -> (usize, usize) {
        let find = self.find.read(cx).value();
        self.requests
            .iter()
            .map(|r| replace::count(r, &find))
            .filter(|n| *n > 0)
            .fold((0, 0), |(t, c), n| (t + n, c + 1))
    }

    fn focus_find(&self, window: &mut Window, cx: &mut App) {
        self.find.update(cx, |s, cx| s.focus(window, cx));
    }
}

impl Render for ReplaceForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let label = |text: &'static str| div().text_xs().text_color(muted).child(text);
        let (total, requests) = self.found(cx);
        let summary = if self.find.read(cx).value().is_empty() {
            format!(
                "Looks in the URL, params, headers, body and auth of {} request{}, matching case; scripts are left alone.",
                self.requests.len(),
                if self.requests.len() == 1 { "" } else { "s" }
            )
        } else if total == 0 {
            "Not found.".to_owned()
        } else {
            format!(
                "Found {total} time{} in {requests} request{}. They're saved as soon as you replace.",
                if total == 1 { "" } else { "s" },
                if requests == 1 { "" } else { "s" }
            )
        };
        v_flex()
            .gap_3()
            .child(v_flex().gap_1().child(label("Find")).child(Input::new(&self.find).small()))
            .child(v_flex().gap_1().child(label("Replace with")).child(Input::new(&self.with).small()))
            .child(div().id("replace-summary").text_xs().text_color(muted).child(summary))
    }
}
