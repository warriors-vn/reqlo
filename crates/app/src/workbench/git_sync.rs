//! Keeping a collection's chosen folder in step with it, as the Git-friendly
//! files a Git export writes, so it can be committed with the code.

use std::hash::{Hash, Hasher};

use super::*;
use reqlo_core::git_export;

/// How often the collections are looked at for changes to write out.
const GIT_SYNC_TICK: std::time::Duration = std::time::Duration::from_millis(1500);

impl Workbench {
    pub(super) fn start_git_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(GIT_SYNC_TICK).await;
                if this.update_in(cx, |this, window, cx| this.tick(window, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Every so often: takes in what another window saved, then writes out
    /// the synced folders (the first window only, so they aren't raced).
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let version = self.store.data_version();
        if version != self.data_version {
            self.data_version = version;
            self.reload(window, cx);
        }
        if !self.secondary {
            self.git_sync_due(window, cx);
        }
    }

    /// Opens a window of its own on the same data.
    pub(super) fn new_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.store.reopen() {
            Ok(store) => crate::open_window(store, true, false, cx),
            Err(e) => self.notify_error(e.to_string(), window, cx),
        }
    }

    /// The files for collection `id`, secrets left out as in an export.
    pub(super) fn git_files(&self, id: &str) -> Option<Vec<git_export::GitFile>> {
        let mut export = self.store.export_collection(&self.data, id)?;
        redact::Redactor::default().collection_export(&mut export);
        Some(git_export::files(&export))
    }

    /// Writes out each synced collection whose files changed since the last
    /// write. A failure is told once, until it writes again.
    fn git_sync_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets: Vec<(String, String)> =
            self.data.collections.iter().filter_map(|c| Some((c.id.clone(), c.git_sync.clone()?))).collect();
        self.git_synced.retain(|id, _| targets.iter().any(|(t, _)| t == id));
        for (id, dir) in targets {
            let Some(files) = self.git_files(&id) else { continue };
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            dir.hash(&mut hasher);
            for f in &files {
                (&f.path, &f.content).hash(&mut hasher);
            }
            let hash = hasher.finish();
            if self.git_synced.get(&id).is_some_and(|(h, _)| *h == hash) {
                continue;
            }
            match reqlo_core::git_sync::apply(std::path::Path::new(&dir), &id, &files) {
                Ok(changes) => {
                    if (changes.written > 0 || changes.removed > 0) && self.main == Main::Collection(id.clone()) {
                        self.git_panel.update(cx, |g, cx| g.refresh(cx));
                    }
                    self.git_synced.insert(id, (hash, None));
                }
                Err(e) => {
                    let told = self.git_synced.get(&id).is_some_and(|(h, err)| *h == hash && err.is_some());
                    self.git_synced.insert(id.clone(), (hash, Some(e.clone())));
                    if !told {
                        let name = self.data.collections.iter().find(|c| c.id == id).map(|c| c.name.clone());
                        let message = t!("git_sync.failed", name = name.unwrap_or_default(), error = e).into_owned();
                        self.notify_error(message, window, cx);
                    }
                }
            }
        }
    }

    pub(super) fn git_sync_of(&self, target: &Main) -> Option<(String, Option<String>)> {
        let Main::Collection(id) = target else { return None };
        let c = self.data.collections.iter().find(|c| &c.id == id)?;
        Some((id.clone(), c.git_sync.clone()))
    }

    /// Asks for the folder to keep collection `id` in, and starts syncing.
    pub(super) fn choose_git_sync(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = id.to_owned();
        let picked = crate::files::pick_folder(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(dir) = picked.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update_in(cx, |this, window, cx| this.set_git_sync(&id, Some(dir), window, cx));
        })
        .detach();
    }

    pub(super) fn set_git_sync(
        &mut self,
        id: &str,
        dir: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.data.collections.iter_mut().find(|c| c.id == id) else { return };
        c.git_sync = dir.as_ref().map(|d| d.display().to_string());
        let c = c.clone();
        self.persist(&c, window, cx);
        self.git_synced.remove(id);
        let message = match &dir {
            Some(d) => t!("git_sync.on", name = c.name, path = d.display()).into_owned(),
            None => t!("git_sync.off", name = c.name).into_owned(),
        };
        window.push_notification(Notification::success(message), cx);
        if dir.is_some() {
            self.git_sync_due(window, cx);
        }
        if self.main == Main::Collection(id.to_owned()) {
            self.git_panel.update(cx, |g, cx| g.set_dir(dir, cx));
        }
        cx.notify();
    }
}
