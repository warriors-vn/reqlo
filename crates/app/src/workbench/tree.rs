//! Dragging collections, folders and requests around the sidebar.

use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::duplicate;
use reqlo_core::model::{ApiRequest, Collection, Folder};
use reqlo_core::tree::{self, Dragged, DropOn};
use rust_i18n::t;

use super::{Main, TreeItem, Workbench};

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
                let name = if self.picked.len() > 1 && self.picked.contains(id) {
                    crate::i18n::plural("sidebar.found", self.picked.len())
                } else if r.name.trim().is_empty() {
                    t!("sidebar.untitled").into_owned()
                } else {
                    r.name.clone()
                };
                (Dragged::Request(id.clone()), name)
            }
            _ => return None,
        };
        Some(TreeDrag { item, name: name.into(), grab: Point::default() })
    }

    /// Drops a dragged row; dragging one of the picked requests moves them all.
    pub(super) fn drop_on(&mut self, item: &Dragged, on: &DropOn, window: &mut Window, cx: &mut Context<Self>) {
        let items = match item {
            Dragged::Request(id) if self.picked.contains(id) => {
                self.picked_in_order(cx).into_iter().map(Dragged::Request).collect()
            }
            _ => vec![item.clone()],
        };
        self.move_items(items, on, window, cx);
    }

    /// Moves each item in turn, so dropped together they keep their order.
    pub(super) fn move_items(&mut self, items: Vec<Dragged>, on: &DropOn, window: &mut Window, cx: &mut Context<Self>) {
        let mut any = false;
        for item in &items {
            // A request dropped before itself, one of the moved, stays put.
            if matches!((item, on), (Dragged::Request(a), DropOn::Request(b)) if a == b) {
                continue;
            }
            if !self.move_one(item, on, window, cx) {
                break;
            }
            any = true;
        }
        if any {
            self.reload(window, cx);
        }
    }

    /// Moves one item and keeps `data` in step; false if saving it failed.
    fn move_one(&mut self, item: &Dragged, on: &DropOn, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let d = &self.data;
        let Some(moved) = tree::move_item(&d.collections, &d.folders, &d.requests, item, on) else { return true };
        if moved.is_empty() {
            return true;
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
            return false;
        }
        // The open request's editor holds its own copy: keep its place in step.
        if let Main::Request(open) = &self.main
            && let Some(r) = moved.requests.iter().find(|r| &r.id == open)
        {
            self.editor.update(cx, |e, _| e.set_place(r.collection_id.clone(), r.folder_id.clone(), r.position));
        }
        let d = &mut self.data;
        for c in moved.collections {
            if let Some(slot) = d.collections.iter_mut().find(|x| x.id == c.id) {
                *slot = c;
            }
        }
        for f in moved.folders {
            if let Some(slot) = d.folders.iter_mut().find(|x| x.id == f.id) {
                *slot = f;
            }
        }
        for r in moved.requests {
            if let Some(slot) = d.requests.iter_mut().find(|x| x.id == r.id) {
                *slot = r;
            }
        }
        true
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

/// The sidebar's sections, as `'static` names: the tree, favorites, and
/// search results. A request can show in more than one.
pub(super) fn section(name: &str) -> &'static str {
    match name {
        "fav-" => "fav-",
        "found-" => "found-",
        _ => "",
    }
}

// The tree's keys. The cursor is a row, not the open item: the arrows move it
// without opening anything, and Enter opens it.
impl Workbench {
    /// What a row is, as the cursor names it; headings are no row.
    fn cursor_of(&self, item: &TreeItem) -> Option<(&'static str, Main)> {
        match *item {
            TreeItem::Request { section, index, .. } => {
                self.data.requests.get(index).map(|r| (section, Main::Request(r.id.clone())))
            }
            TreeItem::Folder { index, .. } => self.data.folders.get(index).map(|f| ("", Main::Folder(f.id.clone()))),
            TreeItem::Collection { index } => {
                self.data.collections.get(index).map(|c| ("", Main::Collection(c.id.clone())))
            }
            TreeItem::Heading(_) | TreeItem::Drafts => None,
        }
    }

    /// The rows as the cursor names them, with their place in the list.
    fn cursor_rows(&self, cx: &App) -> Vec<(usize, (&'static str, Main))> {
        let items = self.tree_items(cx);
        items.iter().enumerate().filter_map(|(ix, item)| self.cursor_of(item).map(|c| (ix, c))).collect()
    }

    /// Where the cursor is among `rows`; with none, the open item's row.
    fn cursor_at(&self, rows: &[(usize, (&'static str, Main))]) -> Option<usize> {
        let at = |want: &dyn Fn(&(&'static str, Main)) -> bool| rows.iter().position(|(_, c)| want(c));
        self.tree_cursor
            .as_ref()
            .and_then(|cursor| at(&|c| c == cursor))
            .or_else(|| at(&|c| c.0.is_empty() && c.1 == self.main))
            .or_else(|| at(&|c| c.1 == self.main))
    }

    fn place_cursor(&mut self, row: (usize, (&'static str, Main)), cx: &mut Context<Self>) {
        self.tree_scroll.scroll_to_item(row.0, ScrollStrategy::Nearest);
        self.tree_cursor = Some(row.1);
        cx.notify();
    }

    /// Takes the keys into the tree, the cursor on the first row unless it
    /// already sits on one.
    pub(super) fn focus_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.cursor_rows(cx);
        let keep = self.tree_cursor.as_ref().is_some_and(|cursor| rows.iter().any(|(_, c)| c == cursor));
        if !keep && let Some(first) = rows.into_iter().next() {
            self.place_cursor(first, cx);
        }
        self.tree_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn step_tree_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        let rows = self.cursor_rows(cx);
        if rows.is_empty() {
            return;
        }
        let next = match self.cursor_at(&rows) {
            Some(at) => at.saturating_add_signed(by).min(rows.len() - 1),
            None if by < 0 => rows.len() - 1,
            None => 0,
        };
        let row = rows[next].clone();
        self.place_cursor(row, cx);
    }

    /// Right: unfolds a folded container; on an open one, moves to its first row.
    pub(super) fn expand_tree_cursor(&mut self, cx: &mut Context<Self>) {
        let rows = self.cursor_rows(cx);
        let Some(at) = self.cursor_at(&rows) else { return };
        let (_, (_, target)) = &rows[at];
        let (Main::Collection(id) | Main::Folder(id)) = target else { return };
        if self.collapsed.remove(id) {
            self.tree_cursor = Some(rows[at].1.clone());
            cx.notify();
        } else if let Some(child) =
            rows.get(at + 1).filter(|(_, (_, next))| self.parent_of(next).as_ref() == Some(target))
        {
            let child = child.clone();
            self.place_cursor(child, cx);
        }
    }

    /// Left: folds an open container; otherwise moves to the row's parent.
    pub(super) fn collapse_tree_cursor(&mut self, cx: &mut Context<Self>) {
        let rows = self.cursor_rows(cx);
        let Some(at) = self.cursor_at(&rows) else { return };
        let (section, target) = rows[at].1.clone();
        if let Main::Collection(id) | Main::Folder(id) = &target
            && self.collapsed.insert(id.clone())
        {
            self.tree_cursor = Some((section, target));
            cx.notify();
            return;
        }
        if !section.is_empty() {
            return;
        }
        let Some(parent) = self.parent_of(&target) else { return };
        if let Some(row) = rows.iter().find(|(_, c)| c.0.is_empty() && c.1 == parent) {
            let row = row.clone();
            self.place_cursor(row, cx);
        }
    }

    pub(super) fn open_tree_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.cursor_rows(cx);
        let Some(at) = self.cursor_at(&rows) else { return };
        let row = rows[at].clone();
        self.tree_cursor = Some(row.1.clone());
        self.open(row.1.1, window, cx);
        // Opening a request may hand the keys to its editor: keep them here.
        self.tree_focus.focus(window, cx);
    }

    /// Scrolls the sidebar to the open item's row in the tree, if it shows
    /// one: opened from a tab or the palette, it may be off screen.
    pub(super) fn reveal_in_tree(&mut self, cx: &App) {
        if !matches!(self.main, Main::Request(_) | Main::Folder(_) | Main::Collection(_)) {
            return;
        }
        let rows = self.cursor_rows(cx);
        // The row clicked (a favorite, say) over the item's row in the tree.
        let clicked = self.tree_cursor.as_ref().filter(|c| c.1 == self.main);
        let row = clicked
            .and_then(|cursor| rows.iter().find(|(_, c)| c == cursor))
            .or_else(|| rows.iter().find(|(_, c)| c.0.is_empty() && c.1 == self.main))
            .or_else(|| rows.iter().find(|(_, c)| c.1 == self.main));
        if let Some((ix, cursor)) = row.cloned() {
            self.tree_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            // The keys carry on from the open row.
            self.tree_cursor = Some(cursor);
        }
    }

    /// The folder or collection a row sits in, in the tree.
    fn parent_of(&self, target: &Main) -> Option<Main> {
        let (collection, folder) = match target {
            Main::Request(id) => {
                let r = self.data.requests.iter().find(|r| &r.id == id)?;
                (r.collection_id.clone()?, r.folder_id.clone())
            }
            Main::Folder(id) => {
                let f = self.data.folders.iter().find(|f| &f.id == id)?;
                (f.collection_id.clone(), f.parent_folder_id.clone())
            }
            _ => return None,
        };
        Some(folder.map_or(Main::Collection(collection), Main::Folder))
    }
}
