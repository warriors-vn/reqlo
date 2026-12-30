//! An editable key/value table: query params, headers, variables, form rows.
//! A blank row always waits at the bottom; typing into it adds the next.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::kv_text::{self, TextRow};
use reqlo_core::model::{Kv, new_id};
use rust_i18n::t;

use crate::assets::Ph;
use crate::var_suggest::VarSuggest;

struct Row {
    id: String,
    enabled: bool,
    secret: Option<bool>,
    key: Entity<InputState>,
    value: Entity<InputState>,
    suggest: [Entity<VarSuggest>; 2],
}

pub struct KvEditor {
    id: SharedString,
    rows: Vec<Row>,
    key_placeholder: SharedString,
    value_placeholder: SharedString,
    columns: (SharedString, SharedString),
    /// Whether rows have an on/off checkbox.
    toggles: bool,
    /// Whether the rows can be edited as `Key: Value` text.
    bulk: bool,
    /// The text, while the rows are edited as text.
    text: Option<Entity<EditorState>>,
    _text_subscription: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

pub enum KvEvent {
    Changed,
}

impl EventEmitter<KvEvent> for KvEditor {}

impl KvEditor {
    pub fn new(
        id: impl Into<SharedString>,
        items: &[Kv],
        key_placeholder: &str,
        value_placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            id: id.into(),
            rows: Vec::new(),
            key_placeholder: SharedString::from(key_placeholder.to_owned()),
            value_placeholder: SharedString::from(value_placeholder.to_owned()),
            columns: (t!("words.key").into_owned().into(), t!("words.value").into_owned().into()),
            toggles: true,
            bulk: false,
            text: None,
            _text_subscription: None,
            _subscriptions: Vec::new(),
        };
        this.set_items(items, window, cx);
        this
    }

    /// The column headings, "Key" and "Value" unless set.
    pub fn columns(mut self, key: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.columns = (key.into(), value.into());
        self
    }

    /// Rows without an on/off checkbox, for lists where every row counts.
    pub fn without_toggles(mut self) -> Self {
        self.toggles = false;
        self
    }

    /// Offers editing the rows as `Key: Value` lines too.
    pub fn bulk_editable(mut self) -> Self {
        self.bulk = true;
        self
    }

    /// Replaces every row, e.g. when another request is opened.
    pub fn set_items(&mut self, items: &[Kv], window: &mut Window, cx: &mut Context<Self>) {
        self.set_rows(items, window, cx);
        if let Some(text) = &self.text {
            let value = serialize(items);
            text.update(cx, |t, cx| t.set_value(value, window, cx));
        }
    }

    fn set_rows(&mut self, items: &[Kv], window: &mut Window, cx: &mut Context<Self>) {
        self.rows.clear();
        self._subscriptions.clear();
        for kv in items {
            self.push_row(kv.clone(), window, cx);
        }
        self.push_row(Kv::default(), window, cx);
        cx.notify();
    }

    /// The rows as data, without the trailing blank one.
    pub fn items(&self, cx: &App) -> Vec<Kv> {
        if let Some(text) = &self.text {
            return self.rows_in(&text.read(cx).value(), cx);
        }
        self.rows
            .iter()
            .map(|row| Kv {
                id: row.id.clone(),
                key: row.key.read(cx).value().to_string(),
                value: row.value.read(cx).value().to_string(),
                enabled: row.enabled,
                secret: row.secret,
            })
            .filter(|kv| !kv.key.is_empty() || !kv.value.is_empty())
            .collect()
    }

    /// The rows `text` describes, keeping each line's id and secret flag
    /// from the row it was.
    fn rows_in(&self, text: &str, cx: &App) -> Vec<Kv> {
        let old: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| !r.key.read(cx).value().is_empty() || !r.value.read(cx).value().is_empty())
            .collect();
        kv_text::parse(text)
            .into_iter()
            .enumerate()
            .map(|(ix, row)| Kv {
                id: old.get(ix).map(|r| r.id.clone()).unwrap_or_else(new_id),
                key: row.key,
                value: row.value,
                enabled: row.enabled,
                secret: old.get(ix).and_then(|r| r.secret),
            })
            .filter(|kv| !kv.key.is_empty() || !kv.value.is_empty())
            .collect()
    }

    /// Switches between rows and `Key: Value` text.
    fn toggle_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.text.is_some() {
            let items = self.items(cx);
            self.text = None;
            self._text_subscription = None;
            self.set_rows(&items, window, cx);
            return;
        }
        let value = serialize(&self.items(cx));
        let placeholder = format!(
            "{}: {}\n# {}: {}",
            self.key_placeholder,
            self.value_placeholder,
            self.key_placeholder,
            t!("kvtext.disabled")
        );
        let text = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(false)
                .soft_wrap(true)
                .placeholder(placeholder)
                .default_value(value)
        });
        self._text_subscription = Some(cx.subscribe(&text, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.emit(KvEvent::Changed);
            }
        }));
        text.update(cx, |t, cx| t.focus(window, cx));
        self.text = Some(text);
        cx.notify();
    }

    fn push_row(&mut self, kv: Kv, window: &mut Window, cx: &mut Context<Self>) {
        let key = cx.new(|cx| {
            InputState::new(window, cx).placeholder(self.key_placeholder.clone()).default_value(kv.key.clone())
        });
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(self.value_placeholder.clone())
                .masked(kv.is_secret())
                .default_value(kv.value.clone())
        });
        for input in [&key, &value] {
            self._subscriptions.push(cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.grow_if_needed(window, cx);
                    cx.emit(KvEvent::Changed);
                }
            }));
        }
        let id = if kv.id.is_empty() { new_id() } else { kv.id };
        let suggest = [VarSuggest::attach(&key, cx), VarSuggest::attach(&value, cx)];
        self.rows.push(Row { id, enabled: kv.enabled, secret: kv.secret, key, value, suggest });
    }

    fn grow_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let last_used = self
            .rows
            .last()
            .is_some_and(|row| !row.key.read(cx).value().is_empty() || !row.value.read(cx).value().is_empty());
        if last_used {
            self.push_row(Kv::default(), window, cx);
            cx.notify();
        }
    }

    fn remove(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.rows.len() {
            self.rows.remove(ix);
            if self.rows.is_empty() {
                self.push_row(Kv::default(), window, cx);
            }
            cx.emit(KvEvent::Changed);
            cx.notify();
        }
    }
}

fn serialize(items: &[Kv]) -> String {
    let rows: Vec<TextRow> = items.iter().map(|kv| TextRow::new(&kv.key, &kv.value, kv.enabled)).collect();
    kv_text::serialize(&rows)
}

impl Render for KvEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let last = self.rows.len().saturating_sub(1);
        v_flex()
            .id(ElementId::Name(self.id.clone()))
            .w_full()
            .child(
                h_flex()
                    .gap_2()
                    .px_1()
                    .pb_1()
                    .text_xs()
                    .text_color(muted)
                    .when(self.text.is_some(), |el| {
                        el.child(
                            div()
                                .flex_1()
                                .child(t!("kvtext.hint", key = self.columns.0, value = self.columns.1).into_owned()),
                        )
                    })
                    .when(self.text.is_none(), |el| {
                        el.when(self.toggles, |el| el.child(div().w(px(22.))))
                            .child(div().flex_1().child(self.columns.0.clone()))
                            .child(div().flex_1().child(self.columns.1.clone()))
                    })
                    .child(div().w(px(28.)).when(self.bulk, |el| {
                        let as_text = self.text.is_none();
                        el.child(
                            Button::new((SharedString::from(format!("{}-bulk", self.id)), 0usize))
                                .ghost()
                                .xsmall()
                                .icon(if as_text { Ph::TextAlignLeft } else { Ph::Rows })
                                .tooltip(if as_text {
                                    t!("kv.as_text").into_owned()
                                } else {
                                    t!("kv.as_rows").into_owned()
                                })
                                .on_click(cx.listener(|this, _, window, cx| this.toggle_text(window, cx))),
                        )
                    })),
            )
            .when_some(self.text.clone(), |el, text| {
                el.child(
                    div()
                        .h(px(160.))
                        .child(Editor::new(&text).small().font_family(cx.theme().mono_font_family.clone()).h_full()),
                )
            })
            .when(self.text.is_none(), |el| {
                el.children(self.rows.iter().enumerate().map(|(ix, row)| {
                    let is_blank = ix == last;
                    h_flex()
                        .gap_2()
                        .px_1()
                        .py_0p5()
                        .border_t_1()
                        .border_color(border)
                        .when(self.toggles, |el| {
                            el.child(div().w(px(22.)).child(
                                Checkbox::new((self.id.clone(), ix)).checked(row.enabled).disabled(is_blank).on_click(
                                    cx.listener(move |this, checked: &bool, _, cx| {
                                        if let Some(row) = this.rows.get_mut(ix) {
                                            row.enabled = *checked;
                                            cx.emit(KvEvent::Changed);
                                            cx.notify();
                                        }
                                    }),
                                ),
                            ))
                        })
                        .child(
                            VarSuggest::wrap(&row.suggest[0], Input::new(&row.key).small().appearance(false), cx)
                                .flex_1(),
                        )
                        .child(
                            VarSuggest::wrap(&row.suggest[1], Input::new(&row.value).small().appearance(false), cx)
                                .flex_1(),
                        )
                        .child(div().w(px(28.)).when(!is_blank, |el| {
                            el.child(
                                Button::new((SharedString::from(format!("{}-del", self.id)), ix))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .tooltip(t!("certs.remove").into_owned())
                                    .tab_stop(false)
                                    .on_click(cx.listener(move |this, _, window, cx| this.remove(ix, window, cx))),
                            )
                        }))
                }))
            })
    }
}
