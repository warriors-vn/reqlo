//! A request's past in its synced folder's Git history, and bringing an
//! older version of it back.

use super::*;
use crate::git_history::{GitHistory, Restore};

impl Workbench {
    /// The synced folder and the file in it of request `id`, and the file as
    /// it reads now.
    pub(super) fn request_git_file(&self, id: &str) -> Option<(std::path::PathBuf, String, String)> {
        let r = self.request(id)?;
        let c = self.data.collections.iter().find(|c| Some(&c.id) == r.collection_id.as_ref())?;
        let dir = std::path::PathBuf::from(c.git_sync.as_ref()?);
        let file = self.git_files(&c.id)?.into_iter().find(|f| {
            serde_json::from_str::<serde_json::Value>(&f.content)
                .is_ok_and(|v| v.get("id").and_then(|v| v.as_str()) == Some(id))
        })?;
        Some((dir, file.path, file.content))
    }

    pub(super) fn open_git_history(&mut self, target: Main, window: &mut Window, cx: &mut Context<Self>) {
        let Main::Request(id) = target else { return };
        let Some((dir, path, current)) = self.request_git_file(&id) else { return };
        let Some(name) = self.request(&id).map(|r| r.name.clone()) else { return };
        let view = cx.new(|cx| GitHistory::new(dir, path, current, cx));
        cx.subscribe_in(&view, window, move |this, _, event: &Restore, window, cx| {
            this.restore_request(&id, event, window, cx)
        })
        .detach();
        let title = t!("git.history_title", name = name).into_owned();
        window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(760.)).child(view.clone()));
    }

    /// Request `id` takes the state an older file of it holds; where it sits,
    /// and the secrets the files leave out, stay as they are.
    fn restore_request(&mut self, id: &str, restore: &Restore, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.request(id).cloned() else { return };
        let mut old: ApiRequest = match serde_json::from_str(&restore.text) {
            Ok(r) => r,
            Err(e) => return self.notify_error(t!("git.restore_failed", error = e).into_owned(), window, cx),
        };
        reqlo_core::redact::restore::request(&mut old, &current);
        old.id.clone_from(&current.id);
        old.workspace_id.clone_from(&current.workspace_id);
        old.collection_id.clone_from(&current.collection_id);
        old.folder_id.clone_from(&current.folder_id);
        old.position = current.position;
        old.favorite = current.favorite;
        old.updated_at = now_ms();
        self.persist(&old, window, cx);
        if let Some(r) = self.data.requests.iter_mut().find(|r| r.id == id) {
            *r = old.clone();
        }
        window.close_dialog(cx);
        if self.main == Main::Request(id.to_owned()) {
            self.open(Main::Request(id.to_owned()), window, cx);
        }
        let message = t!("git.restored", name = old.name, short = restore.short).into_owned();
        window.push_notification(Notification::success(message), cx);
        cx.notify();
    }
}
