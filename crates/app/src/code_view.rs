//! The body of the "Code" dialog: the open request as a cURL command, a
//! JavaScript fetch call or a Python requests call, ready to copy.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::Button,
    h_flex,
    input::{Editor, EditorState},
    tab::{Tab, TabBar},
    v_flex,
};
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{prelude::*, *};
use reqlo_core::resolve::Parts;
use reqlo_core::snippet::{self, Lang};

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
        let selected = Lang::ALL.iter().position(|l| *l == self.lang).unwrap_or(0);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let unresolved = &self.parts.unresolved;
        let note = (!unresolved.is_empty()).then(|| {
            let names = unresolved.iter().map(|n| format!("{{{{{n}}}}}")).collect::<Vec<_>>().join(", ");
            format!("{names} isn't defined, so it was left empty.")
        });
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        TabBar::new("code-langs")
                            .small()
                            .selected_index(selected)
                            .children(Lang::ALL.map(|l| Tab::new().label(l.short_label())))
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                this.show(Lang::ALL[*ix], window, cx);
                            })),
                    )
                    .child(
                        Button::new("copy-code")
                            .small()
                            .outline()
                            .label(if self.copied { "Copied" } else { "Copy" })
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
            .child(div().text_xs().text_color(muted).child(
                "Variables are filled in and auth is applied, so the code may hold secrets. \
                 Files are read from where they were chosen.",
            ))
            .when_some(note, |el, note| el.child(div().text_xs().text_color(theme.danger).child(note)))
    }
}
