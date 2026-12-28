//! Dragging collections, folders and requests around the sidebar.

use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::duplicate;
use reqlo_core::model::{ApiRequest, Collection, Folder};
use reqlo_core::tree::{self, Dragged, DropOn};

use super::{Main, Workbench};

/// A sidebar row on the move; also draws itself under the pointer.
#[derive(Clone)]
pub(super) struct TreeDrag {
    pub item: Dragged,
    name: SharedString,
    /// Where the pointer grabbed the row: the label is drawn from there.
    grab: Point<Pixels>,
}

impl TreeDrag {
    /// The same drag, drawn from where the pointer took hold of the row.
    pub fn grabbed_at(&self, grab: Point<Pixels>) -> Self {
        Self { grab, ..self.clone() }
    }
}

impl Render for TreeDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let label = h_flex()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_md()
            .opacity(0.9)
            .child(self.name.clone());
        div().pl(self.grab.x + px(12.)).pt(self.grab.y + px(8.)).child(label)
    }
}

/// Where a row takes what is dropped on it.
pub(super) fn drop_on(target: &Main) -> Option<DropOn> {
    match target {
        Main::Collection(id) => Some(DropOn::Collection(id.clone())),
        Main::Folder(id) => Some(DropOn::Folder(id.clone())),
        Main::Request(id) => Some(DropOn::Request(id.clone())),
        _ => None,
    }
}

impl Workbench {
    pub(super) fn tree_drag(&self, target: &Main) -> Option<TreeDrag> {
        let d = &self.data;
        let (item, name) = match target {
            Main::Collection(id) => {
                (Dragged::Collection(id.clone()), d.collections.iter().find(|c| &c.id == id)?.name.clone())
            }
            Main::Folder(id) => (Dragged::Folder(id.clone()), d.folders.iter().find(|f| &f.id == id)?.name.clone()),
            Main::Request(id) => {
                let r = d.requests.iter().find(|r| &r.id == id)?;
                let name = if r.name.trim().is_empty() { "Untitled request".to_owned() } else { r.name.clone() };
                (Dragged::Request(id.clone()), name)
            }
            _ => return None,
        };
        Some(TreeDrag { item, name: name.into(), grab: Point::default() })
    }

    pub(super) fn drop_on(&mut self, item: &Dragged, on: &DropOn, window: &mut Window, cx: &mut Context<Self>) {
        let d = &self.data;
        let Some(moved) = tree::move_item(&d.collections, &d.folders, &d.requests, item, on) else { return };
        if moved.is_empty() {
            return;
        }
        // Show where it went.
        match on {
            DropOn::Collection(id) | DropOn::Folder(id) => {
                self.collapsed.remove(id);
            }
            _ => {}
        }
        if let Some(c) = moved.requests.first().and_then(|r| r.collection_id.clone()) {
            self.collapsed.remove(&c);
        }
        let saved = moved.collections.iter().try_for_each(|c| self.store.put::<Collection>(c)).and_then(|_| {
            moved.folders.iter().try_for_each(|f| self.store.put::<Folder>(f))?;
            moved.requests.iter().try_for_each(|r| self.store.put::<ApiRequest>(r))
        });
        if let Err(e) = saved {
            self.notify_error(format!("Couldn't move it: {e}"), window, cx);
        }
        // The open request's editor holds its own copy: keep its place in step.
        if let Main::Request(open) = &self.main
            && let Some(r) = moved.requests.iter().find(|r| &r.id == open)
        {
            self.editor.update(cx, |e, _| e.set_place(r.collection_id.clone(), r.folder_id.clone(), r.position));
        }
        self.reload(window, cx);
    }
}

impl Workbench {
    /// Copies a request, collection or environment and opens the copy.
    pub(super) fn duplicate(&mut self, target: Main, window: &mut Window, cx: &mut Context<Self>) {
        let d = &self.data;
        let (opened, saved) = match &target {
            Main::Request(id) => {
                let Some(copy) = duplicate::request(&d.requests, id) else { return };
                (Main::Request(copy.id.clone()), self.store.put(&copy))
            }
            Main::Collection(id) => {
                let Some((copy, folders, requests)) =
                    duplicate::collection(&d.collections, &d.folders, &d.requests, id)
                else {
                    return;
                };
                let saved = self.store.put(&copy).and_then(|_| {
                    folders.iter().try_for_each(|f| self.store.put(f))?;
                    requests.iter().try_for_each(|r| self.store.put(r))
                });
                (Main::Collection(copy.id.clone()), saved)
            }
            Main::Environment(id) => {
                let Some(copy) = duplicate::environment(&d.environments, id) else { return };
                (Main::Environment(copy.id.clone()), self.store.put(&copy))
            }
            _ => return,
        };
        if let Err(e) = saved {
            self.notify_error(format!("Couldn't duplicate it: {e}"), window, cx);
            return;
        }
        self.reload(window, cx);
        if matches!(opened, Main::Environment(_)) {
            self.refresh_env_select(window, cx);
        }
        self.open(opened, window, cx);
    }
}
