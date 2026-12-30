//! Past executions: a searchable list grouped by day on the left, the chosen
//! entry's request and saved response on the right.

pub(crate) mod compare;

use rust_i18n::t;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    resizable::{h_resizable, resizable_panel},
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::history::{self, StatusFilter};
use reqlo_core::model::{HistoryEntry, Millis, now_ms};

use crate::net::Response;
use crate::response_view::ResponseView;
use crate::theme::{format_bytes, method_color, status_color};
use crate::workbench::keys;

/// Every row of the list is this tall, a pixel of it the gap below, so the
/// list can be a uniform list.
const LIST_ROW: f32 = 47.;

/// A list row before it is built: a group heading or an index into `entries`.
enum ListItem {
    Heading(&'static str),
    Entry(usize),
}

pub enum HistoryEvent {
    /// Open the request an entry was sent from, or a copy of it if it's gone.
    Open(String),
    /// A new draft holding the entry's request as it was sent.
    Restore(String),
    TogglePin(String),
    Delete(String),
    Clear,
    /// Save the whole history as a HAR file.
    ExportHar,
}

impl EventEmitter<HistoryEvent> for HistoryView {}

pub struct HistoryView {
    entries: Vec<HistoryEntry>,
    selected: Option<String>,
    status: StatusFilter,
    query: Entity<InputState>,
    response: Entity<ResponseView>,
    confirm_clear: bool,
    /// Picking two entries to compare instead of one to look at.
    comparing: bool,
    picked: Vec<String>,
    /// The list's scroll position: a new filter starts it from the top.
    list_scroll: UniformListScrollHandle,
    /// The list takes Up and Down once a row is clicked.
    list_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// What the response panel shows for a saved entry.
pub fn saved_response(entry: &HistoryEntry) -> Response {
    Response {
        status: entry.status.unwrap_or(0),
        status_text: entry.status.map(crate::net::http_reason).unwrap_or_default().into(),
        headers: entry.response_headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        url: entry.resolved_url.clone().unwrap_or_else(|| entry.url.clone()),
        body: entry.response_body.clone().into_bytes(),
        size: entry.size_bytes as usize,
        truncated: entry.response_body_truncated,
        duration: Duration::from_secs_f64(entry.duration_ms.max(0.0) / 1000.0),
        error: entry.error_message.clone(),
        mocked: false,
        timing: None,
        version: String::new(),
        visual: None,
    }
}

/// Local midnight today, so "Today" and "Yesterday" follow the user's clock.
fn today_start() -> Millis {
    jiff::ZonedDateTime::now().start_of_day().map(|d| d.timestamp().as_millisecond()).unwrap_or_else(|_| now_ms())
}

/// "Thu 24 Dec 2026, 14:05" in local time.
pub(crate) fn local_time(at: Millis) -> String {
    jiff::Timestamp::from_millisecond(at)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%a %-d %b %Y, %H:%M").to_string())
        .unwrap_or_default()
}

impl HistoryView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t!("history.search").into_owned()));
        let response = cx.new(|cx| ResponseView::new(window, cx));
        let subs = vec![cx.subscribe_in(&query, window, |this, _, e: &InputEvent, window, cx| {
            if let InputEvent::Change = e {
                this.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
                this.select_first_visible(window, cx);
            }
        })];
        Self {
            entries: Vec::new(),
            selected: None,
            status: StatusFilter::All,
            query,
            response,
            confirm_clear: false,
            comparing: false,
            picked: Vec::new(),
            list_scroll: UniformListScrollHandle::new(),
            list_focus: cx.focus_handle(),
            _subscriptions: subs,
        }
    }

    /// Replaces the list, keeping the selection when the entry is still there.
    pub fn set_entries(&mut self, entries: Vec<HistoryEntry>, window: &mut Window, cx: &mut Context<Self>) {
        self.entries = entries;
        self.confirm_clear = false;
        self.picked.retain(|id| self.entries.iter().any(|e| &e.id == id));
        let keep = self.selected.clone().filter(|id| self.entries.iter().any(|e| &e.id == id));
        match keep {
            Some(id) => self.select(Some(id), window, cx),
            None => self.select_first_visible(window, cx),
        }
    }

    fn visible(&self, query: &str) -> Vec<&HistoryEntry> {
        history::filter(&self.entries, query, self.status)
    }

    fn select_first_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_string();
        let visible = self.visible(&query);
        if self.selected.as_ref().is_some_and(|id| visible.iter().any(|e| &e.id == id)) {
            return cx.notify();
        }
        // The first row on screen: pinned entries are listed first.
        let first = history::group(&visible, today_start(), now_ms())
            .first()
            .and_then(|(_, items)| items.first())
            .map(|e| e.id.clone());
        self.select(first, window, cx);
    }

    /// Selects the entry `by` rows along the list as it shows, headings
    /// skipped, and scrolls it into view.
    fn step_selection(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.comparing {
            return;
        }
        let query = self.query.read(cx).value().to_string();
        let visible = self.visible(&query);
        // Each entry with its place in the list, counting the headings.
        let mut rows: Vec<(usize, String)> = Vec::new();
        let mut ix = 0;
        for (_, group) in history::group(&visible, today_start(), now_ms()) {
            ix += 1;
            for e in group {
                rows.push((ix, e.id.clone()));
                ix += 1;
            }
        }
        if rows.is_empty() {
            return;
        }
        let next = match self.selected.as_ref().and_then(|id| rows.iter().position(|(_, r)| r == id)) {
            Some(at) => at.saturating_add_signed(by).min(rows.len() - 1),
            None => 0,
        };
        let (ix, id) = rows.swap_remove(next);
        self.list_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.select(Some(id), window, cx);
    }

    fn select(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let response = id.as_ref().and_then(|id| self.entries.iter().find(|e| &e.id == id)).map(saved_response);
        self.response.update(cx, |r, cx| r.set_response(response, window, cx));
        self.selected = id;
        cx.notify();
    }

    /// Picks an entry for the comparison, or drops it; a third pick replaces
    /// the earliest.
    fn toggle_pick(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(ix) = self.picked.iter().position(|p| *p == id) {
            self.picked.remove(ix);
        } else {
            if self.picked.len() == 2 {
                self.picked.remove(0);
            }
            self.picked.push(id);
        }
        cx.notify();
    }

    fn toggle_compare(&mut self, cx: &mut Context<Self>) {
        self.comparing = !self.comparing;
        self.picked.clear();
        if self.comparing
            && let Some(id) = self.selected.clone()
        {
            self.picked.push(id);
        }
        cx.notify();
    }

    fn row(&self, entry: &HistoryEntry, now: Millis, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let pick = self.picked.iter().position(|p| *p == entry.id);
        let selected =
            if self.comparing { pick.is_some() } else { self.selected.as_deref() == Some(entry.id.as_str()) };
        let id = entry.id.clone();
        let name = if entry.request_name.trim().is_empty() {
            t!("sidebar.untitled")
        } else {
            entry.request_name.as_str().into()
        };
        let url = entry.resolved_url.as_deref().unwrap_or(&entry.url).to_owned();
        let status = match entry.status {
            Some(s) => div().text_color(status_color(s, cx)).child(s.to_string()),
            None => div().text_color(theme.danger).child("ERR"),
        };
        let muted = theme.muted_foreground;
        h_flex()
            .id(SharedString::from(format!("history-{}", entry.id)))
            .size_full()
            .px_2()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |el| el.bg(theme.accent).text_color(theme.accent_foreground))
            .when(!selected, |el| el.hover(|s| s.bg(theme.accent.opacity(0.5))))
            .when(self.comparing, |el| {
                el.child(
                    div()
                        .size(px(18.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .map(|d| match pick {
                            Some(_) => d
                                .bg(theme.primary)
                                .border_color(theme.primary)
                                .text_color(theme.primary_foreground)
                                .child(Icon::new(IconName::Check).xsmall()),
                            None => d.border_color(theme.border),
                        }),
                )
            })
            .child(
                div()
                    .w(px(52.))
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(method_color(entry.method, cx))
                    .child(entry.method.as_str()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(name.into_owned()))
                    .child(div().text_xs().text_color(muted).truncate().child(url)),
            )
            .child(
                v_flex()
                    .flex_none()
                    .items_end()
                    .text_xs()
                    .child(status.font_weight(FontWeight::SEMIBOLD))
                    .child(div().text_color(muted).child(crate::i18n::ago(entry.executed_at, now))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.list_focus.focus(window, cx);
                if this.comparing {
                    this.toggle_pick(id.clone(), cx);
                } else {
                    this.select(Some(id.clone()), window, cx);
                }
            }))
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.query.read(cx).value().to_string();
        let visible = self.visible(&query);
        let shown = visible.len();
        let now = now_ms();
        let groups = history::group(&visible, today_start(), now);
        // Rows are built only while on screen: the list can hold hundreds.
        let at: HashMap<&str, usize> = self.entries.iter().enumerate().map(|(i, e)| (e.id.as_str(), i)).collect();
        let mut items: Vec<ListItem> = Vec::new();
        for (label, group) in groups {
            items.push(ListItem::Heading(label));
            items.extend(group.iter().filter_map(|e| at.get(e.id.as_str()).map(|&i| ListItem::Entry(i))));
        }
        let items = Rc::new(items);
        let list = uniform_list(
            "history-list",
            items.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|i| {
                        let row = match items[i] {
                            ListItem::Heading(label) => div()
                                .size_full()
                                .flex()
                                .items_end()
                                .px_2()
                                .pb_1()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(crate::i18n::day_group(label))
                                .into_any_element(),
                            ListItem::Entry(ix) => match this.entries.get(ix) {
                                Some(e) => this.row(e, now, cx),
                                None => div().into_any_element(),
                            },
                        };
                        div().h(px(LIST_ROW)).pb_px().child(row)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.list_scroll)
        .track_focus(&self.list_focus)
        .key_context(keys::TREE_CONTEXT)
        .on_action(cx.listener(|this, _: &keys::TreeDown, window, cx| this.step_selection(1, window, cx)))
        .on_action(cx.listener(|this, _: &keys::TreeUp, window, cx| this.step_selection(-1, window, cx)))
        .size_full()
        .px_2()
        .pb_2();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let empty = if self.entries.is_empty() {
            Some(t!("history.empty").into_owned())
        } else if shown == 0 {
            Some(t!("history.no_match").into_owned())
        } else {
            None
        };
        let filter_ix = StatusFilter::ALL.iter().position(|s| *s == self.status).unwrap_or(0);
        let confirming = self.confirm_clear;
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .p_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(Input::new(&self.query).small().id("history-search").cleanable(true))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                TabBar::new("history-status")
                                    .segmented()
                                    .xsmall()
                                    .selected_index(filter_ix)
                                    .children(StatusFilter::ALL.iter().map(|s| {
                                        Tab::new().label(match s {
                                            StatusFilter::All => t!("history.all").into_owned(),
                                            StatusFilter::Success => t!("history.success").into_owned(),
                                            StatusFilter::Error => t!("history.errors").into_owned(),
                                        })
                                    }))
                                    .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                        this.status = StatusFilter::ALL[*ix];
                                        this.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
                                        this.select_first_visible(window, cx);
                                    })),
                            )
                            .child(div().flex_1())
                            .when(self.entries.len() > 1, |el| {
                                el.child(
                                    Button::new("history-compare-toggle")
                                        .xsmall()
                                        .map(|b| if self.comparing { b.primary() } else { b.ghost() })
                                        .label(if self.comparing {
                                            t!("history.done", n = self.picked.len()).into_owned()
                                        } else {
                                            t!("common.compare").into_owned()
                                        })
                                        .tooltip(t!("history.compare_hint").into_owned())
                                        .on_click(cx.listener(|this, _, _, cx| this.toggle_compare(cx))),
                                )
                            })
                            .when(!self.entries.is_empty(), |el| {
                                el.child(
                                    Button::new("history-export-har")
                                        .xsmall()
                                        .ghost()
                                        .label(t!("history.export_har").into_owned())
                                        .tooltip(t!("history.export_har_hint").into_owned())
                                        .on_click(cx.listener(|_, _, _, cx| cx.emit(HistoryEvent::ExportHar))),
                                )
                                .child(
                                    Button::new("history-clear")
                                        .xsmall()
                                        .map(|b| if confirming { b.danger() } else { b.ghost() })
                                        .label(if confirming {
                                            t!("history.clear_again").into_owned()
                                        } else {
                                            t!("history.clear").into_owned()
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.confirm_clear {
                                                this.confirm_clear = false;
                                                cx.emit(HistoryEvent::Clear);
                                            } else {
                                                this.confirm_clear = true;
                                                cx.notify();
                                            }
                                        })),
                                )
                            }),
                    ),
            )
            .child(v_flex().flex_1().min_h_0().map(|el| match empty {
                Some(text) => el.child(div().p_5().text_sm().text_color(muted).child(text)),
                None => el.child(list),
            }))
            .child(div().px_3().py_1().border_t_1().border_color(theme.border).text_xs().text_color(muted).child({
                let total = self.entries.len();
                let all = crate::i18n::plural("history.count", total);
                if shown == total { all } else { t!("history.shown", shown = shown, all = all).into_owned() }
            }))
            .into_any_element()
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        if self.comparing {
            let find = |id: &String| self.entries.iter().find(|e| &e.id == id);
            if let [a, b] = self.picked.as_slice()
                && let (Some(a), Some(b)) = (find(a), find(b))
            {
                let (older, newer) = if a.executed_at <= b.executed_at { (a, b) } else { (b, a) };
                return compare::render(older, newer, cx);
            }
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(muted)
                .child(t!("history.pick_two", n = self.picked.len()).into_owned())
                .into_any_element();
        }
        let Some(entry) = self.selected.as_ref().and_then(|id| self.entries.iter().find(|e| &e.id == id)) else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(muted)
                .child(t!("history.pick").into_owned())
                .into_any_element();
        };
        let id = entry.id.clone();
        let name = if entry.request_name.trim().is_empty() {
            t!("sidebar.untitled")
        } else {
            entry.request_name.as_str().into()
        };
        let url = entry.resolved_url.as_deref().unwrap_or(&entry.url).to_owned();
        let mut meta = vec![local_time(entry.executed_at)];
        if let Some(env) = &entry.environment_name {
            meta.push(t!("history.environment", env = env).into_owned());
        }
        meta.push(format_bytes(entry.size_bytes as usize));
        let action = |id: &str, label: String, icon: IconName| {
            Button::new(SharedString::from(format!("history-{label}-{id}"))).small().icon(icon).label(label)
        };
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .p_3()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.into_owned()),
                            )
                            .child(action(&id, t!("history.open").into_owned(), IconName::ExternalLink).on_click({
                                let id = id.clone();
                                cx.listener(move |_, _, _, cx| cx.emit(HistoryEvent::Open(id.clone())))
                            }))
                            .child(action(&id, t!("history.restore").into_owned(), IconName::Copy).ghost().on_click({
                                let id = id.clone();
                                cx.listener(move |_, _, _, cx| cx.emit(HistoryEvent::Restore(id.clone())))
                            }))
                            .child(
                                Button::new("history-pin")
                                    .small()
                                    .ghost()
                                    .icon(if entry.pinned { IconName::StarFill } else { IconName::Star })
                                    .tooltip(if entry.pinned {
                                        t!("history.unpin").into_owned()
                                    } else {
                                        t!("history.pin").into_owned()
                                    })
                                    .on_click({
                                        let id = id.clone();
                                        cx.listener(move |_, _, _, cx| cx.emit(HistoryEvent::TogglePin(id.clone())))
                                    }),
                            )
                            .child(
                                Button::new("history-delete")
                                    .small()
                                    .ghost()
                                    .icon(IconName::Delete)
                                    .tooltip(t!("history.delete").into_owned())
                                    .on_click(
                                        cx.listener(move |_, _, _, cx| cx.emit(HistoryEvent::Delete(id.clone()))),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(method_color(entry.method, cx))
                                    .child(entry.method.as_str()),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(url)),
                    )
                    .child(div().text_xs().text_color(muted).child(meta.join(" · "))),
            )
            .child(div().flex_1().min_h_0().child(self.response.clone()))
            .into_any_element()
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.render_list(cx);
        let detail = self.render_detail(cx);
        let border = cx.theme().border;
        h_resizable("history")
            .child(resizable_panel().size(px(380.)).size_range(px(280.)..px(640.)).child(list))
            .child(resizable_panel().child(div().size_full().border_l_1().border_color(border).child(detail)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, HistoryEntry, saved_response};

    #[test]
    fn saved_response_carries_status_and_body() {
        let entry = HistoryEntry {
            status: Some(404),
            duration_ms: 1500.0,
            response_body: "{}".into(),
            size_bytes: 2,
            ..HistoryEntry::default()
        };
        let r = saved_response(&entry);
        assert_eq!((r.status, r.status_text.as_str()), (404, "Not Found"));
        assert_eq!(r.duration, Duration::from_millis(1500));
        assert_eq!(r.body, b"{}");
        assert!(saved_response(&HistoryEntry::default()).status_text.is_empty());
    }
}
