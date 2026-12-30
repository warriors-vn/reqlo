//! The command palette: one search over the workbench's commands, the
//! workspace's requests and its environments.

use rust_i18n::t;
use std::rc::Rc;

use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, kbd::Kbd};
use gpui_kit::{prelude::*, *};

use reqlo_core::model::ApiRequest;

use super::keys::{self, CONTEXT};
use super::{Main, Workbench};
use crate::theme::request_badge;

/// What a palette row does when chosen.
enum Pick {
    Action(Box<dyn Action>),
    Request(String),
    Environment(Option<String>),
}

impl Workbench {
    pub(super) fn show_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_palette(window, cx);
        let mut groups = Vec::new();
        let mut picks: Vec<Vec<Pick>> = Vec::new();

        let mut commands = CommandGroup::new().label(t!("palette.commands").into_owned());
        let mut command_picks = Vec::new();
        for (action, title) in keys::commands() {
            let binding = Kbd::binding_for_action(action.as_ref(), Some(CONTEXT), window);
            commands = commands.item(CommandItem::new().label(title.clone()).child(move |_, _| {
                h_flex().w_full().justify_between().gap_2().child(title.clone()).children(binding.clone())
            }));
            command_picks.push(Pick::Action(action));
        }
        groups.push(commands);
        picks.push(command_picks);

        if !self.data.requests.is_empty() {
            let mut requests = CommandGroup::new().label(t!("settings.requests").into_owned());
            let mut request_picks = Vec::new();
            for request in &self.data.requests {
                let name = SharedString::from(if request.name.is_empty() {
                    "Untitled".to_string()
                } else {
                    request.name.clone()
                });
                let path = SharedString::from(self.request_path(request));
                let (badge, color) = request_badge(request, cx);
                let muted = cx.theme().muted_foreground;
                let item = CommandItem::new()
                    .label(name.clone())
                    .keywords([path.clone(), request.url.clone().into(), badge.into()])
                    .child({
                        let (name, path) = (name.clone(), path.clone());
                        move |_, _| {
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(div().w(px(52.)).flex_none().text_xs().text_color(color).child(badge))
                                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                                .child(div().flex_none().text_xs().text_color(muted).child(path.clone()))
                        }
                    });
                requests = requests.item(item);
                request_picks.push(Pick::Request(request.id.clone()));
            }
            groups.push(requests);
            picks.push(request_picks);
        }

        if !self.data.environments.is_empty() {
            let mut environments = CommandGroup::new().label(t!("settings.environments").into_owned());
            let mut env_picks = Vec::new();
            let choices = std::iter::once((None, t!("palette.no_env").into_owned().to_string()))
                .chain(self.data.environments.iter().map(|e| (Some(e.id.clone()), format!("Use {}", e.name))));
            for (id, label) in choices {
                environments = environments
                    .item(CommandItem::new().label(label).keywords(["environment"]).checked(id == self.active_env));
                env_picks.push(Pick::Environment(id));
            }
            groups.push(environments);
            picks.push(env_picks);
        }

        let picks = Rc::new(picks);
        let this = cx.entity().downgrade();
        let focus = self.focus.clone();
        let state = cx.new(|cx| CommandState::new(window, cx));
        window.open_dialog(cx, {
            let state = state.clone();
            move |dialog, _, _| {
                let picks = picks.clone();
                let this = this.clone();
                let focus = focus.clone();
                let mut command = Command::new(&state)
                    .placeholder(t!("palette.search").into_owned())
                    .max_h(px(420.))
                    .on_confirm(move |ix, window, cx| {
                        let Some(pick) = picks.get(ix.section).and_then(|s| s.get(ix.row)) else {
                            return;
                        };
                        window.close_dialog(cx);
                        focus.focus(window, cx);
                        match pick {
                            Pick::Action(action) => focus.dispatch_action(action.as_ref(), window, cx),
                            Pick::Request(id) => {
                                let id = id.clone();
                                let _ = this.update(cx, |wb, cx| wb.open(Main::Request(id), window, cx));
                            }
                            Pick::Environment(id) => {
                                let id = id.clone();
                                let _ = this.update(cx, |wb, cx| {
                                    wb.set_active_env(id, cx);
                                    wb.refresh_env_select(window, cx);
                                });
                            }
                        }
                    });
                for group in groups.iter().cloned() {
                    command = command.group(group);
                }
                dialog.w(px(560.)).close_button(false).margin_top(px(80.)).child(command)
            }
        });
        state.update(cx, |s, cx| s.focus(window, cx));
    }

    /// Where a request lives: its collection and folders, or Drafts.
    pub(super) fn request_path(&self, request: &ApiRequest) -> String {
        let Some(collection) = &request.collection_id else {
            return "Drafts".into();
        };
        let mut parts = Vec::new();
        let mut folder = request.folder_id.clone();
        while let Some(id) = folder {
            let Some(f) = self.data.folders.iter().find(|f| f.id == id) else { break };
            parts.push(f.name.clone());
            folder = f.parent_folder_id.clone();
        }
        if let Some(c) = self.data.collections.iter().find(|c| &c.id == collection) {
            parts.push(c.name.clone());
        }
        parts.reverse();
        parts.join(" / ")
    }
}
