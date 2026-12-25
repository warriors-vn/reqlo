//! The last response: status line, body and headers.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, h_flex,
    input::{Editor, EditorState},
    spinner::Spinner,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::{prelude::*, *};

use crate::net::Response;
use crate::theme::{format_bytes, format_duration, status_color};

pub struct ResponseView {
    response: Option<Response>,
    sending: bool,
    tab: usize,
    body: Entity<EditorState>,
}

/// Pretty-prints JSON; anything else is shown as text (lossy for binary).
pub fn display_body(response: &Response) -> String {
    let text = String::from_utf8_lossy(&response.body);
    let looks_json = response.content_type().contains("json") || text.trim_start().starts_with(['{', '[']);
    if looks_json && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
        return serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.into_owned());
    }
    text.into_owned()
}

impl ResponseView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let body = cx.new(|cx| EditorState::new(window, cx).language("json").line_number(true).soft_wrap(true));
        Self { response: None, sending: false, tab: 0, body }
    }

    pub fn set_sending(&mut self, sending: bool, cx: &mut Context<Self>) {
        self.sending = sending;
        cx.notify();
    }

    pub fn set_response(&mut self, response: Option<Response>, window: &mut Window, cx: &mut Context<Self>) {
        let text = response.as_ref().map(display_body).unwrap_or_default();
        self.body.update(cx, |s, cx| s.set_value(text, window, cx));
        self.response = response;
        self.sending = false;
        cx.notify();
    }
}

impl Render for ResponseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let placeholder = |text: String| {
            div().size_full().flex().items_center().justify_center().text_sm().text_color(muted).child(text)
        };
        if self.sending {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .child(Spinner::new())
                .child(div().text_sm().text_color(muted).child("Sending…"))
                .into_any_element();
        }
        let Some(r) = &self.response else {
            return placeholder("Send the request to see its response here.".into()).into_any_element();
        };

        let mut status_line = h_flex().gap_3().px_3().py_2().text_sm();
        if r.status > 0 {
            status_line = status_line.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(status_color(r.status, cx))
                    .child(format!("{} {}", r.status, r.status_text)),
            );
        }
        status_line = status_line
            .child(div().text_color(muted).child(format_duration(r.duration)))
            .child(div().text_color(muted).child(format_bytes(r.size)))
            .when(r.truncated, |el| el.child(div().text_color(theme.warning).child("Body truncated for display")));

        let content = if let Some(error) = &r.error {
            div().p_3().text_sm().text_color(theme.danger).child(error.clone()).into_any_element()
        } else if self.tab == 0 {
            div().size_full().child(Editor::new(&self.body).readonly(true).h_full()).into_any_element()
        } else {
            v_flex()
                .id("response-headers")
                .size_full()
                .overflow_y_scroll()
                .p_3()
                .gap_1()
                .children(r.headers.iter().map(|(k, v)| {
                    h_flex()
                        .gap_3()
                        .text_sm()
                        .child(div().w(px(220.)).flex_none().text_color(muted).child(k.clone()))
                        .child(div().flex_1().child(v.clone()))
                }))
                .into_any_element()
        };

        v_flex()
            .size_full()
            .child(
                h_flex().justify_between().border_b_1().border_color(theme.border).child(status_line).child(
                    div().px_3().child(
                        TabBar::new("response-tabs")
                            .small()
                            .selected_index(self.tab)
                            .children([
                                Tab::new().label("Body"),
                                Tab::new().label(format!("Headers {}", r.headers.len())),
                            ])
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.tab = *ix;
                                cx.notify();
                            })),
                    ),
                ),
            )
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }
}
