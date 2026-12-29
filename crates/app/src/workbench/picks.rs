//! Picking several requests in the sidebar, to delete or move them at once:
//! Ctrl (⌘ on macOS) click adds or removes one, Shift click picks the rows
//! between the last one picked and this one.

use gpui_kit::component::{
    ActiveTheme, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::ApiRequest;
use reqlo_core::tree::{Dragged, DropOn};
use rust_i18n::t;

use super::{Main, TreeItem, Workbench};

/// `confirm_delete`'s value while deleting the picked requests waits for
/// its second click.
const CONFIRM_KEY: &str = "picked";

impl Workbench {
    /// The requests in the order the sidebar shows them, each once.
    fn request_order(&self, cx: &App) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.tree_items(cx)
            .into_iter()
            .filter_map(|item| match item {
                TreeItem::Request { index, .. } => self.data.requests.get(index).map(|r| r.id.clone()),
                _ => None,
            })
            .filter(|id| seen.insert(id.clone()))
            .collect()
    }

    /// Handles a click on a request's row with Ctrl or Shift held; false
    /// for a plain click, which opens the row and lets the picks go.
    pub(super) fn pick_click(&mut self, id: &str, modifiers: Modifiers, cx: &mut Context<Self>) -> bool {
        self.confirm_delete = None;
        let open = match &self.main {
            Main::Request(open) => Some(open.clone()),
            _ => None,
        };
        if modifiers.shift {
            let order = self.request_order(cx);
            let anchor = self.pick_anchor.clone().or(open).and_then(|a| order.iter().position(|x| *x == a));
            let here = order.iter().position(|x| x == id);
            self.picked = match (anchor, here) {
                (Some(a), Some(h)) => order[a.min(h)..=a.max(h)].to_vec(),
                _ => vec![id.to_owned()],
            };
            if self.pick_anchor.is_none() {
                self.pick_anchor = Some(id.to_owned());
            }
        } else if Modifiers::secondary(&modifiers, cx) {
            // The open request counts as picked when picking starts.
            if self.picked.is_empty()
                && let Some(open) = open.filter(|o| o != id)
            {
                self.picked.push(open);
            }
            match self.picked.iter().position(|x| x == id) {
                Some(ix) => {
                    self.picked.remove(ix);
                }
                None => self.picked.push(id.to_owned()),
            }
            self.pick_anchor = Some(id.to_owned());
        } else {
            self.clear_picks(cx);
            return false;
        }
        cx.notify();
        true
    }

    pub(super) fn clear_picks(&mut self, cx: &mut Context<Self>) {
        if self.picked.is_empty() && self.pick_anchor.is_none() {
            return;
        }
        self.picked.clear();
        self.pick_anchor = None;
        if self.confirm_delete.as_deref() == Some(CONFIRM_KEY) {
            self.confirm_delete = None;
        }
        cx.notify();
    }

    pub(super) fn is_picked(&self, target: &Main) -> bool {
        matches!(target, Main::Request(id) if self.picked.contains(id))
    }

    /// The picked requests in sidebar order; ones the sidebar doesn't show
    /// (under a folded folder) come last.
    pub(super) fn picked_in_order(&self, cx: &App) -> Vec<String> {
        let order = self.request_order(cx);
        let mut out: Vec<String> = order.into_iter().filter(|id| self.picked.contains(id)).collect();
        let hidden: Vec<String> = self.picked.iter().filter(|id| !out.contains(id)).cloned().collect();
        out.extend(hidden);
        out
    }

    /// Drops picks of requests that are gone.
    pub(super) fn prune_picks(&mut self) {
        let requests = &self.data.requests;
        self.picked.retain(|id| requests.iter().any(|r| &r.id == id));
        if self.picked.is_empty() {
            self.pick_anchor = None;
        }
    }

    /// Deletes the picked requests, on the second click.
    pub(super) fn delete_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picked.is_empty() {
            return;
        }
        if self.confirm_delete.as_deref() != Some(CONFIRM_KEY) {
            self.confirm_delete = Some(CONFIRM_KEY.into());
            cx.notify();
            return;
        }
        self.confirm_delete = None;
        let tab_ix = self.open_tab_index();
        let ids = std::mem::take(&mut self.picked);
        self.pick_anchor = None;
        let failed = ids.iter().find_map(|id| self.store.delete::<ApiRequest>(id).err());
        if let Some(e) = failed {
            self.notify_error(format!("Couldn't delete them all: {e}"), window, cx);
        }
        self.after_delete(tab_ix, window, cx);
    }

    /// Moves the picked requests into a collection or folder, keeping their
    /// order.
    pub(super) fn move_picked(&mut self, on: DropOn, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.picked_in_order(cx).into_iter().map(Dragged::Request).collect();
        self.move_items(items, &on, window, cx);
    }

    /// Where the picked requests can go: every collection and folder, by
    /// path, and Drafts.
    fn destinations(&self) -> Vec<(String, DropOn)> {
        let mut out = Vec::new();
        for c in &self.data.collections {
            out.push((c.name.clone(), DropOn::Collection(c.id.clone())));
            self.folder_destinations(&c.id, None, &c.name, &mut out);
        }
        out.push(("Drafts".into(), DropOn::Drafts));
        out
    }

    fn folder_destinations(&self, collection: &str, parent: Option<&str>, path: &str, out: &mut Vec<(String, DropOn)>) {
        for f in self
            .data
            .folders
            .iter()
            .filter(|f| f.collection_id == collection && f.parent_folder_id.as_deref() == parent)
        {
            let path = format!("{path} / {}", f.name);
            out.push((path.clone(), DropOn::Folder(f.id.clone())));
            self.folder_destinations(collection, Some(&f.id), &path, out);
        }
    }

    /// The bar over the tree while requests are picked.
    pub(super) fn render_pick_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.picked.is_empty() {
            return None;
        }
        let n = self.picked.len();
        let theme = cx.theme();
        let confirming = self.confirm_delete.as_deref() == Some(CONFIRM_KEY);
        let this = cx.entity().downgrade();
        let destinations = self.destinations();
        let delete = Button::new("picked-delete")
            .xsmall()
            .icon(IconName::Delete)
            .tooltip(if confirming { t!("picks.delete_again").into_owned() } else { t!("picks.delete").into_owned() })
            .when(confirming, |b| b.danger().label(format!("Delete {n}?")))
            .when(!confirming, |b| b.ghost())
            .on_click(cx.listener(|this, _, window, cx| this.delete_picked(window, cx)));
        let bar = h_flex()
            .id("pick-bar")
            .mx_2()
            .mt_2()
            .px_2()
            .py_1()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.sidebar_accent)
            .text_sm()
            .child(div().flex_1().child(format!("{n} selected")))
            .child(
                Button::new("picked-move")
                    .xsmall()
                    .ghost()
                    .label(t!("picks2.move").into_owned())
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                        for (label, on) in &destinations {
                            let this = this.clone();
                            let on = on.clone();
                            menu = menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.move_picked(on.clone(), window, cx));
                            }));
                        }
                        menu
                    }),
            )
            .child(delete)
            .child(
                Button::new("picked-clear")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Close)
                    .tooltip(t!("picks.unpick").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.clear_picks(cx))),
            );
        Some(bar.into_any_element())
    }
}
