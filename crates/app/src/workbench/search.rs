//! Search the whole workspace: a dialog with one box, listing every
//! request, collection, folder and environment the text shows up in, and
//! where in it; a click opens it.

use std::collections::HashMap;

use rust_i18n::t;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::{ApiRequest, Collection, Environment, Folder};
use reqlo_core::search::{self, Hit, MAX_HITS, Place, Target};

use super::{Main, Workbench};
use crate::i18n::plural;
use crate::theme::request_badge;

/// How a hit's item reads in the list: a badge (a request's method, or an
/// icon's stand-in), its name and where it lives.
#[derive(Clone)]
struct Label {
    badge: Option<(&'static str, Hsla)>,
    icon: Option<IconName>,
    name: String,
    path: String,
}

impl Workbench {
    pub(super) fn show_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut labels = HashMap::new();
        for c in &self.data.collections {
            labels.insert(
                c.id.clone(),
                Label { badge: None, icon: Some(IconName::Inbox), name: c.name.clone(), path: String::new() },
            );
        }
        for f in &self.data.folders {
            let path = self.folder_path(f);
            labels
                .insert(f.id.clone(), Label { badge: None, icon: Some(IconName::Folder), name: f.name.clone(), path });
        }
        for r in &self.data.requests {
            let path = self.request_path(r);
            labels.insert(
                r.id.clone(),
                Label { badge: Some(request_badge(r, cx)), icon: None, name: r.name.clone(), path },
            );
        }
        for e in &self.data.environments {
            labels.insert(
                e.id.clone(),
                Label {
                    badge: None,
                    icon: Some(IconName::Globe),
                    name: e.name.clone(),
                    path: t!("settings.environments").into_owned(),
                },
            );
        }
        let data = Data {
            collections: self.data.collections.clone(),
            folders: self.data.folders.clone(),
            requests: self.data.requests.clone(),
            environments: self.data.environments.clone(),
        };
        let this = cx.entity().downgrade();
        let panel = cx.new(|cx| SearchPanel::new(data, labels, this, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.w(px(640.)).close_button(false).margin_top(px(80.)).child(panel.clone())
        });
    }

    /// Where a folder lives: its collection and the folders above it.
    fn folder_path(&self, folder: &Folder) -> String {
        let mut parts = Vec::new();
        let mut up = folder.parent_folder_id.clone();
        while let Some(id) = up {
            let Some(f) = self.data.folders.iter().find(|f| f.id == id) else { break };
            parts.push(f.name.clone());
            up = f.parent_folder_id.clone();
        }
        if let Some(c) = self.data.collections.iter().find(|c| c.id == folder.collection_id) {
            parts.push(c.name.clone());
        }
        parts.reverse();
        parts.join(" / ")
    }
}

struct Data {
    collections: Vec<Collection>,
    folders: Vec<Folder>,
    requests: Vec<ApiRequest>,
    environments: Vec<Environment>,
}

pub(super) struct SearchPanel {
    data: Data,
    labels: HashMap<String, Label>,
    workbench: WeakEntity<Workbench>,
    query: Entity<InputState>,
    hits: Vec<Hit>,
    _subscription: Subscription,
}

fn place_label(place: &Place) -> String {
    match place {
        Place::Name => t!("search.name").into_owned(),
        Place::Url => "URL".into(),
        Place::Param(k) => t!("search.param", key = k).into_owned(),
        Place::Header(k) => t!("search.header", key = k).into_owned(),
        Place::Variable(k) => t!("search.variable", key = k).into_owned(),
        Place::Body => "Body".into(),
        Place::Auth => "Auth".into(),
        Place::PreScript => t!("search.pre_script").into_owned(),
        Place::PostScript => t!("search.post_script").into_owned(),
        Place::Check => t!("search.check").into_owned(),
        Place::Extract => "Extract".into(),
        Place::Message => t!("search.message").into_owned(),
        Place::Docs => "Docs".into(),
    }
}

fn id_of(target: &Target) -> &str {
    match target {
        Target::Request(id) | Target::Collection(id) | Target::Folder(id) | Target::Environment(id) => id,
    }
}

impl SearchPanel {
    fn new(
        data: Data,
        labels: HashMap<String, Label>,
        workbench: WeakEntity<Workbench>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t!("search.placeholder").into_owned()));
        query.update(cx, |s, cx| s.focus(window, cx));
        let subscription = cx.subscribe_in(&query, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Change => {
                let q = this.query.read(cx).value().to_string();
                let d = &this.data;
                this.hits = search::search(&q, &d.collections, &d.folders, &d.requests, &d.environments);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(hit) = this.hits.first().cloned() {
                    this.open(&hit.target, window, cx);
                }
            }
            _ => {}
        });
        Self { data, labels, workbench, query, hits: Vec::new(), _subscription: subscription }
    }

    fn open(&self, target: &Target, window: &mut Window, cx: &mut App) {
        let main = match target.clone() {
            Target::Request(id) => Main::Request(id),
            Target::Collection(id) => Main::Collection(id),
            Target::Folder(id) => Main::Folder(id),
            Target::Environment(id) => Main::Environment(id),
        };
        window.close_dialog(cx);
        let _ = self.workbench.update(cx, |wb, cx| {
            wb.focus.focus(window, cx);
            wb.open(main, window, cx)
        });
    }
}

impl Render for SearchPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, mark, mono) = (theme.muted_foreground, theme.warning.opacity(0.35), theme.mono_font_family.clone());
        let empty = self.query.read(cx).value().trim().is_empty();
        let summary = if empty {
            t!("search.hint").into_owned()
        } else if self.hits.is_empty() {
            t!("search.none").into_owned()
        } else if self.hits.len() >= MAX_HITS {
            t!("search.many", n = MAX_HITS).into_owned()
        } else {
            plural("search.found", self.hits.len())
        };
        let rows = self.hits.iter().enumerate().map(|(ix, hit)| {
            let label = self.labels.get(id_of(&hit.target)).cloned();
            let Label { badge, icon, name, path } =
                label.unwrap_or(Label { badge: None, icon: None, name: String::new(), path: String::new() });
            let snippet = StyledText::new(hit.snippet.clone()).with_highlights([(
                hit.at.clone(),
                HighlightStyle { background_color: Some(mark), ..Default::default() },
            )]);
            let target = hit.target.clone();
            v_flex()
                .id(("search-hit", ix))
                .px_2()
                .py_1()
                .gap_0p5()
                .rounded(theme.radius)
                .cursor_pointer()
                .hover(|s| s.bg(theme.accent))
                .on_click(cx.listener(move |this, _, window, cx| this.open(&target, window, cx)))
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .when_some(badge, |el, (badge, color)| {
                            el.child(div().w(px(44.)).flex_none().text_xs().text_color(color).child(badge))
                        })
                        .when_some(icon, |el, icon| {
                            el.child(div().w(px(44.)).flex_none().child(Icon::new(icon).xsmall().text_color(muted)))
                        })
                        .child(div().min_w_0().truncate().child(name))
                        .child(div().flex_1().min_w_0().truncate().text_xs().text_color(muted).child(path))
                        .child(div().flex_none().text_xs().text_color(muted).child(place_label(&hit.place))),
                )
                .child(div().pl(px(52.)).text_xs().font_family(mono.clone()).truncate().child(snippet))
        });
        v_flex()
            .gap_2()
            .child(Input::new(&self.query).prefix(Icon::new(IconName::Search).small().text_color(muted)))
            .child(div().id("search-summary").text_xs().text_color(muted).child(summary))
            .child(v_flex().id("search-hits").max_h(px(420.)).overflow_y_scroll().children(rows))
    }
}
