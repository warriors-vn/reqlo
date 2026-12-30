//! The sidebar rows' right-click menus.

use gpui_kit::component::{
    Icon, IconName,
    input::{InputState, SelectAll},
    menu::{PopupMenu, PopupMenuItem},
};
use gpui_kit::{prelude::*, *};

use super::{Main, Workbench};
use crate::assets::Ph;
use reqlo_core::model::Protocol;
use rust_i18n::t;

impl Workbench {
    /// The actions a row's menu offers, the same as its hover buttons plus
    /// Rename.
    pub(super) fn row_menu(this: WeakEntity<Self>, target: &Main, menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some(wb) = this.upgrade() else { return menu };
        let wb = wb.read(cx);
        // Where a new request or folder made from this row goes.
        let place = match target {
            Main::Collection(id) => Some((id.clone(), None)),
            Main::Folder(id) => {
                wb.data.folders.iter().find(|f| &f.id == id).map(|f| (f.collection_id.clone(), Some(id.clone())))
            }
            _ => None,
        };
        let item =
            |label: &'static str, icon: Icon, run: fn(&mut Workbench, Main, &mut Window, &mut Context<Workbench>)| {
                let (this, target) = (this.clone(), target.clone());
                PopupMenuItem::new(label).icon(icon).on_click(move |_, window, cx| {
                    let _ = this.update(cx, |wb, cx| run(wb, target.clone(), window, cx));
                })
            };
        let container = matches!(target, Main::Collection(_) | Main::Folder(_));
        let mut menu = menu.item(item("Rename", Icon::new(Ph::Pencil), Workbench::rename));
        if let Some((collection, folder)) = place {
            let this = this.clone();
            let (c, f) = (&collection, &folder);
            menu = menu
                .item(PopupMenuItem::new("New request").icon(IconName::Plus).on_click({
                    let (this, c, f) = (this.clone(), c.clone(), f.clone());
                    move |_, window, cx| {
                        let _ = this.update(cx, |wb, cx| wb.new_request(Some(c.clone()), f.clone(), window, cx));
                    }
                }))
                .item(PopupMenuItem::new("New WebSocket request").icon(IconName::Plus).on_click({
                    let (this, c, f) = (this.clone(), c.clone(), f.clone());
                    move |_, window, cx| {
                        let _ = this.update(cx, |wb, cx| {
                            wb.new_request_of(Some(c.clone()), f.clone(), Protocol::Websocket, window, cx)
                        });
                    }
                }))
                .item(PopupMenuItem::new("New folder").icon(IconName::FolderClosed).on_click(move |_, window, cx| {
                    let _ = this.update(cx, |wb, cx| wb.new_folder(collection.clone(), folder.clone(), window, cx));
                }));
        }
        if let Main::Request(id) = target {
            let on = wb.data.requests.iter().any(|r| &r.id == id && r.favorite == Some(true));
            let label = if on { "Remove from favorites" } else { "Add to favorites" };
            menu = menu.item(item(
                label,
                Icon::new(if on { Ph::StarFill } else { Ph::Star }),
                |wb, target, window, cx| {
                    if let Main::Request(id) = target {
                        wb.toggle_favorite(&id, window, cx)
                    }
                },
            ));
        }
        if let Main::Request(id) = target
            && wb.data.requests.iter().any(|r| &r.id == id && r.protocol == Protocol::Http)
        {
            let (this, target) = (this.clone(), target.clone());
            menu = menu.item(PopupMenuItem::new(t!("load.menu").into_owned()).icon(Icon::new(Ph::Timer)).on_click(
                move |_, window, cx| {
                    let _ = this.update(cx, |wb, cx| wb.open_load_test(target.clone(), window, cx));
                },
            ));
        }
        if let Main::Request(id) = target
            && wb.request_git_file(id).is_some()
        {
            let (this, target) = (this.clone(), target.clone());
            menu = menu.item(PopupMenuItem::new(t!("git.history").into_owned()).icon(Icon::new(Ph::GitDiff)).on_click(
                move |_, window, cx| {
                    let _ = this.update(cx, |wb, cx| wb.open_git_history(target.clone(), window, cx));
                },
            ));
        }
        if matches!(target, Main::Request(_) | Main::Collection(_)) {
            menu = menu.item(item("Duplicate", IconName::Copy.into(), Workbench::duplicate));
        }
        if container {
            menu = menu.item(item("Run every request", IconName::Play.into(), Workbench::start_run));
        }
        if let Main::Collection(id) = target {
            let on = wb.mock_running(id);
            let label = if on { t!("mock.stop") } else { t!("mock.start") }.into_owned();
            let (this, id) = (this.clone(), id.clone());
            menu = menu.item(PopupMenuItem::new(label).icon(IconName::Globe).on_click(move |_, window, cx| {
                let _ = this.update(cx, |wb, cx| wb.toggle_mock(id.clone(), window, cx));
            }));
        }
        if let Some((id, _)) = wb.spec_of(target) {
            let this = this.clone();
            menu =
                menu.item(PopupMenuItem::new(t!("spec_sync.button").into_owned()).icon(IconName::RefreshCw).on_click(
                    move |_, window, cx| {
                        let _ = this.update(cx, |wb, cx| wb.sync_spec(&id, window, cx));
                    },
                ));
        }
        if matches!(target, Main::Collection(_)) {
            menu = menu.item(item("Export…", IconName::ArrowUp.into(), |wb, target, window, cx| {
                if let Main::Collection(id) = target {
                    wb.open_collection_export(id, window, cx)
                }
            }));
        }
        if container {
            menu = menu.item(item("Settings", IconName::Settings.into(), Workbench::open));
        }
        menu.separator().item(
            item("Delete", IconName::Delete.into(), |wb, target, window, cx| {
                // The row's own button then asks "Delete?".
                wb.open(target.clone(), window, cx);
                wb.delete(target, window, cx)
            })
            .danger(),
        )
    }

    /// Opens `target` with its name selected, ready to type over.
    pub(super) fn rename(&mut self, target: Main, window: &mut Window, cx: &mut Context<Self>) {
        self.open(target.clone(), window, cx);
        let name: Entity<InputState> = match target {
            Main::Request(_) => self.editor.read(cx).name_input(),
            _ => self.title.clone(),
        };
        name.update(cx, |s, cx| s.focus(window, cx));
        window.dispatch_action(Box::new(SelectAll), cx);
    }
}
