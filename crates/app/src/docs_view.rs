//! Notes on a request, collection or folder, written in Markdown: shown
//! rendered, with an Edit button that swaps in the source.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, InputEvent},
    text::TextView,
    v_flex,
};
use gpui_kit::{prelude::*, *};
use rust_i18n::t;

use crate::assets::Ph;

pub enum DocsEvent {
    Changed,
}

pub struct DocsView {
    editor: Entity<EditorState>,
    /// Showing the source rather than the rendered text.
    editing: bool,
    /// Suppresses the change event while a doc is being loaded.
    loading: bool,
    _subscription: Subscription,
}

impl EventEmitter<DocsEvent> for DocsView {}

impl DocsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
                .line_number(false)
                .soft_wrap(true)
                .placeholder(t!("words.docs_placeholder").into_owned())
        });
        let subscription = cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event
                && !this.loading
            {
                cx.emit(DocsEvent::Changed);
                cx.notify();
            }
        });
        Self { editor, editing: true, loading: false, _subscription: subscription }
    }

    /// Shows another item's docs, rendered unless there are none yet.
    pub fn load(&mut self, docs: &str, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.text(cx) == docs;
        if !same {
            self.loading = true;
            self.editor.update(cx, |s, cx| s.set_value(docs.to_owned(), window, cx));
            self.loading = false;
            // A doc with nothing in it yet opens ready to write.
            self.editing = docs.trim().is_empty();
        }
        if docs.trim().is_empty() {
            self.editing = true;
        }
        cx.notify();
    }

    pub fn text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    fn set_editing(&mut self, editing: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = editing;
        if editing {
            self.editor.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }
}

impl Render for DocsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.text(cx);
        let empty = text.trim().is_empty();
        let editing = self.editing;
        let theme = cx.theme();
        let (muted, border, radius) = (theme.muted_foreground, theme.border, theme.radius);
        let toggle = Button::new("docs-toggle")
            .xsmall()
            .ghost()
            .disabled(empty)
            .icon(if editing { Icon::new(IconName::Eye) } else { Icon::new(Ph::Pencil) })
            .label(if editing { t!("words.preview") } else { t!("words.edit") }.into_owned())
            .on_click(cx.listener(move |this, _, window, cx| this.set_editing(!editing, window, cx)));
        let body: AnyElement = if editing {
            div()
                .min_h(px(180.))
                .border_1()
                .border_color(border)
                .rounded(radius)
                .child(Editor::new(&self.editor).h(px(260.)))
                .into_any_element()
        } else {
            div()
                .id("docs-preview")
                .p_3()
                .border_1()
                .border_color(border)
                .rounded(radius)
                .cursor_text()
                .child(TextView::markdown("docs-text", text).selectable(true))
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    if event.click_count() >= 2 {
                        this.set_editing(true, window, cx);
                    }
                }))
                .into_any_element()
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().text_xs().text_color(muted).child(if editing {
                        t!("words.docs_hint").into_owned()
                    } else {
                        t!("words.docs_dblclick").into_owned()
                    }))
                    .child(toggle),
            )
            .child(body)
    }
}
