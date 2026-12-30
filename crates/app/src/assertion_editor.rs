//! The Tests tab: assertion rules, each with what the last response made of
//! it underneath.

use rust_i18n::t;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, IndexPath, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::check::{self, JsonBody, Observed, effective_operator, kind_label, operator_label, operators};
use reqlo_core::model::{AssertionKind, AssertionOperator, AssertionRule};

use crate::net::Response;

type Choice = SelectState<SearchableVec<SharedString>>;

const KINDS: [AssertionKind; 5] = [
    AssertionKind::Status,
    AssertionKind::JsonBody,
    AssertionKind::Header,
    AssertionKind::ResponseTime,
    AssertionKind::Schema,
];

/// The parts of a response the rules look at, parsed once.
pub struct Received {
    pub status: Option<u16>,
    pub headers: Vec<(String, String)>,
    pub duration_ms: u64,
    pub json: JsonBody,
}

impl Received {
    pub fn of(response: &Response) -> Self {
        Self {
            status: response.error.is_none().then_some(response.status),
            headers: response.headers.clone(),
            duration_ms: response.duration.as_millis() as u64,
            json: JsonBody::read(response.content_type(), &response.body),
        }
    }

    pub fn observed(&self) -> Observed<'_> {
        Observed { status: self.status, headers: &self.headers, duration_ms: self.duration_ms, json: &self.json }
    }
}

struct Row {
    id: String,
    enabled: bool,
    kind: AssertionKind,
    operator: AssertionOperator,
    kind_choice: Entity<Choice>,
    operator_choice: Entity<Choice>,
    path: Entity<InputState>,
    expected: Entity<InputState>,
    /// The JSON Schema, for a schema rule: made when the row becomes one.
    schema: Option<Entity<EditorState>>,
    _subscriptions: Vec<Subscription>,
}

pub struct AssertionEditor {
    rows: Vec<Row>,
    last: Option<Rc<Received>>,
}

pub enum AssertionEvent {
    Changed,
}

impl EventEmitter<AssertionEvent> for AssertionEditor {}

fn operator_items(kind: AssertionKind) -> SearchableVec<SharedString> {
    SearchableVec::new(operators(kind).iter().map(|o| SharedString::from(operator_label(*o))).collect::<Vec<_>>())
}

fn path_placeholder(kind: AssertionKind) -> String {
    match kind {
        AssertionKind::Header => t!("assert.header").into_owned(),
        AssertionKind::Schema => t!("assert.schema_path").into_owned(),
        _ => "data.items[0].id".into(),
    }
}

impl AssertionEditor {
    pub fn new() -> Self {
        Self { rows: Vec::new(), last: None }
    }

    pub fn set_items(&mut self, rules: &[AssertionRule], window: &mut Window, cx: &mut Context<Self>) {
        self.rows.clear();
        for rule in rules {
            self.push_row(rule.clone(), window, cx);
        }
        cx.notify();
    }

    pub fn set_last(&mut self, last: Option<Rc<Received>>, cx: &mut Context<Self>) {
        self.last = last;
        cx.notify();
    }

    pub fn items(&self, cx: &App) -> Vec<AssertionRule> {
        self.rows
            .iter()
            .map(|row| AssertionRule {
                id: row.id.clone(),
                enabled: row.enabled,
                kind: row.kind,
                path: row.path.read(cx).value().to_string(),
                operator: row.operator,
                expected: match (&row.schema, row.kind) {
                    (Some(schema), AssertionKind::Schema) => schema.read(cx).value().to_string(),
                    _ => row.expected.read(cx).value().to_string(),
                },
            })
            .collect()
    }

    pub fn enabled_count(&self) -> usize {
        self.rows.iter().filter(|r| r.enabled).count()
    }

    /// The outcomes of the enabled rules against the last response.
    pub fn outcomes(&self, cx: &App) -> Option<Vec<check::Outcome>> {
        let last = self.last.as_ref()?;
        Some(check::evaluate(&self.items(cx), &last.observed()))
    }

    fn push_row(&mut self, rule: AssertionRule, window: &mut Window, cx: &mut Context<Self>) {
        let operator = effective_operator(&rule);
        let kinds: Vec<SharedString> = KINDS.iter().map(|k| kind_label(*k).into()).collect();
        let kind_ix = KINDS.iter().position(|k| *k == rule.kind);
        let kind_choice =
            cx.new(|cx| SelectState::new(SearchableVec::new(kinds), kind_ix.map(IndexPath::new), window, cx));
        let op_ix = operators(rule.kind).iter().position(|o| *o == operator);
        let operator_choice =
            cx.new(|cx| SelectState::new(operator_items(rule.kind), op_ix.map(IndexPath::new), window, cx));
        let path = cx.new(|cx| {
            InputState::new(window, cx).placeholder(path_placeholder(rule.kind)).default_value(rule.path.clone())
        });
        let expected = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("assert.expected").into_owned())
                .default_value(rule.expected.clone())
        });
        let id = rule.id.clone();

        let mut subs = Vec::new();
        let rid = id.clone();
        subs.push(cx.subscribe_in(
            &kind_choice,
            window,
            move |this, _, event: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
                let Some(kind) = KINDS.into_iter().find(|k| kind_label(*k) == label.as_ref()) else { return };
                this.set_kind(&rid, kind, window, cx);
            },
        ));
        let rid = id.clone();
        subs.push(cx.subscribe_in(
            &operator_choice,
            window,
            move |this, _, event: &SelectEvent<SearchableVec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
                let Some(row) = this.rows.iter_mut().find(|r| r.id == rid) else { return };
                if let Some(op) = operators(row.kind).iter().find(|o| operator_label(**o) == label.as_ref()) {
                    row.operator = *op;
                    cx.emit(AssertionEvent::Changed);
                    cx.notify();
                }
            },
        ));
        for input in [&path, &expected] {
            subs.push(cx.subscribe_in(input, window, |_, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    cx.emit(AssertionEvent::Changed);
                    cx.notify();
                }
            }));
        }
        let schema = (rule.kind == AssertionKind::Schema).then(|| self.schema_editor(&rule.expected, window, cx));
        self.rows.push(Row {
            id,
            enabled: rule.enabled,
            kind: rule.kind,
            operator,
            kind_choice,
            operator_choice,
            path,
            expected,
            schema,
            _subscriptions: subs,
        });
    }

    fn schema_editor(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<EditorState> {
        let text = if text.trim().is_empty() { "{\n  \"type\": \"object\"\n}" } else { text };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx).language("json").line_number(true).soft_wrap(true).default_value(text)
        });
        cx.subscribe_in(&editor, window, |_, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                cx.emit(AssertionEvent::Changed);
                cx.notify();
            }
        })
        .detach();
        editor
    }

    /// Switching kind keeps the operator when the new kind offers it.
    fn set_kind(&mut self, id: &str, kind: AssertionKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter_mut().find(|r| r.id == id) else { return };
        if row.kind == kind {
            return;
        }
        row.kind = kind;
        if !operators(kind).contains(&row.operator) {
            row.operator = operators(kind)[0];
        }
        let op_ix = operators(kind).iter().position(|o| *o == row.operator);
        row.operator_choice.update(cx, |s, cx| {
            s.set_items(operator_items(kind), window, cx);
            s.set_selected_index(op_ix.map(IndexPath::new), window, cx);
        });
        row.path.update(cx, |s, cx| s.set_placeholder(path_placeholder(kind), window, cx));
        if kind == AssertionKind::Schema && row.schema.is_none() {
            let editor = self.schema_editor("", window, cx);
            if let Some(row) = self.rows.iter_mut().find(|r| r.id == id) {
                row.schema = Some(editor);
            }
        }
        cx.emit(AssertionEvent::Changed);
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A second rule is more often about the body than another status.
        let rule = if self.rows.iter().any(|r| r.kind == AssertionKind::Status) {
            AssertionRule {
                kind: AssertionKind::JsonBody,
                operator: AssertionOperator::Exists,
                expected: String::new(),
                ..AssertionRule::default()
            }
        } else {
            AssertionRule::default()
        };
        self.push_row(rule, window, cx);
        if let Some(row) = self.rows.last() {
            let target = if row.kind == AssertionKind::Status { &row.expected } else { &row.path };
            target.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.emit(AssertionEvent::Changed);
        cx.notify();
    }

    fn remove(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.rows.len() {
            self.rows.remove(ix);
            cx.emit(AssertionEvent::Changed);
            cx.notify();
        }
    }
}

impl Render for AssertionEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outcomes = self.outcomes(cx).unwrap_or_default();
        let theme = cx.theme();
        let (muted, border, success, danger) = (theme.muted_foreground, theme.border, theme.success, theme.danger);
        let summary = (!outcomes.is_empty()).then(|| {
            let passed = outcomes.iter().filter(|o| o.passed).count();
            (passed, outcomes.len())
        });
        v_flex()
            .id("assertions")
            .w_full()
            .gap_2()
            .when(self.rows.is_empty(), |el| {
                el.child(div().text_sm().text_color(muted).child(
                    "Check each response automatically: its status, a header, a value in its JSON, its shape \
                     against a JSON Schema, or how long it took.",
                ))
            })
            .children(self.rows.iter().enumerate().map(|(ix, row)| {
                let outcome = outcomes.iter().find(|o| o.rule_id == row.id);
                let has_path = matches!(row.kind, AssertionKind::JsonBody | AssertionKind::Header);
                let is_schema = row.kind == AssertionKind::Schema;
                let has_path = has_path || is_schema;
                let has_expected = !matches!(row.operator, AssertionOperator::Exists | AssertionOperator::Matches);
                v_flex()
                    .gap_1()
                    .py_1()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Checkbox::new(("assert-on", ix)).checked(row.enabled).on_click(cx.listener(
                                move |this, checked: &bool, _, cx| {
                                    if let Some(row) = this.rows.get_mut(ix) {
                                        row.enabled = *checked;
                                        cx.emit(AssertionEvent::Changed);
                                        cx.notify();
                                    }
                                },
                            )))
                            .child(
                                div().w(px(130.)).child(Select::new(&row.kind_choice).small().id(("assert-kind", ix))),
                            )
                            .child(div().flex_1().when(has_path, |el| el.child(Input::new(&row.path).small())))
                            .child(
                                div()
                                    .w(px(130.))
                                    .child(Select::new(&row.operator_choice).small().id(("assert-op", ix))),
                            )
                            .child(
                                div().w(px(160.)).when(has_expected, |el| el.child(Input::new(&row.expected).small())),
                            )
                            .child(
                                Button::new(("assert-del", ix))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .tooltip(t!("certs.remove").into_owned())
                                    .on_click(cx.listener(move |this, _, _, cx| this.remove(ix, cx))),
                            ),
                    )
                    .when_some(row.schema.as_ref().filter(|_| is_schema), |el, schema| {
                        el.child(div().pl(px(30.)).h(px(160.)).child(Editor::new(schema).h_full()))
                    })
                    .when_some(outcome.filter(|_| row.enabled), |el, o| {
                        let color = if o.passed { success } else { danger };
                        el.child(
                            h_flex()
                                .pl(px(30.))
                                .gap_1()
                                .text_xs()
                                .text_color(color)
                                .child(Icon::new(if o.passed { IconName::Check } else { IconName::Close }).xsmall())
                                .child(o.message.clone()),
                        )
                    })
            }))
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        Button::new("add-assertion")
                            .small()
                            .outline()
                            .icon(IconName::Plus)
                            .label(t!("assert.add").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    )
                    .child(div().text_xs().text_color(muted).child(match summary {
                        Some((1, 1)) => t!("assert.one_passed").into_owned(),
                        Some((0, 1)) => t!("assert.one_failed").into_owned(),
                        Some((p, t)) if p == t => t!("assert.all_passed", n = t).into_owned(),
                        Some((p, t)) => t!("assert.some_passed", passed = p, n = t).into_owned(),
                        None if self.rows.is_empty() => String::new(),
                        None => t!("assert.send").into_owned(),
                    })),
            )
    }
}
