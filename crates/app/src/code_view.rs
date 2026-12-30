//! The body of the "Code" dialog: the open request as code in one of the
//! languages and clients `snippet` writes, ready to copy.

use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState},
    v_flex,
};
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{prelude::*, *};
use reqlo_core::resolve::Parts;
use reqlo_core::snippet::{self, Lang};
use rust_i18n::t;

pub struct CodeView {
    parts: Parts,
    lang: Lang,
    /// The language last picked, shared with the workbench so the dialog
    /// reopens on it and the copy shortcut uses it.
    remembered: Rc<Cell<Lang>>,
    code: Entity<EditorState>,
    copied: bool,
}

impl CodeView {
    pub fn new(parts: Parts, remembered: Rc<Cell<Lang>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let code = cx.new(|cx| EditorState::new(window, cx).line_number(true).soft_wrap(true));
        let lang = remembered.get();
        let mut view = Self { parts, lang, remembered, code, copied: false };
        view.show(lang, window, cx);
        view
    }

    fn show(&mut self, lang: Lang, window: &mut Window, cx: &mut Context<Self>) {
        self.lang = lang;
        self.remembered.set(lang);
        self.copied = false;
        let text = snippet::generate(lang, &self.parts);
        self.code.update(cx, |s, cx| {
            s.set_highlighter(lang.highlight(), cx);
            s.set_value(text, window, cx);
        });
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(snippet::generate(self.lang, &self.parts)));
        self.copied = true;
        cx.notify();
    }
}

impl Render for CodeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let unresolved = &self.parts.unresolved;
        let note = (!unresolved.is_empty()).then(|| {
            let names = unresolved.iter().map(|n| format!("{{{{{n}}}}}")).collect::<Vec<_>>().join(", ");
            t!("code.undefined", names = names).into_owned()
        });
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_start()
                    .gap_3()
                    .child(h_flex().flex_wrap().gap_1().children(Lang::ALL.into_iter().enumerate().map(
                        |(ix, lang)| {
                            let button = Button::new(("code-lang", ix))
                                .xsmall()
                                .label(lang.short_label())
                                .tooltip(lang.label())
                                .selected(lang == self.lang)
                                .on_click(cx.listener(move |this, _, window, cx| this.show(lang, window, cx)));
                            if lang == self.lang { button.primary() } else { button.ghost() }
                        },
                    )))
                    .child(
                        Button::new("copy-code")
                            .small()
                            .outline()
                            .label(if self.copied { t!("code.copied") } else { t!("code.copy") }.into_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    ),
            )
            .child(
                div()
                    .h(px(360.))
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .child(Editor::new(&self.code).readonly(true).h_full()),
            )
            .child(div().text_xs().text_color(muted).child(t!("code.note").into_owned()))
            .when_some(note, |el, note| el.child(div().text_xs().text_color(theme.danger).child(note)))
    }
}
