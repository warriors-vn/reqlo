//! The body of the "Import cURL" dialog: a box to paste a command into and a
//! preview of the request it makes.

use gpui_kit::component::{
    ActiveTheme as _, h_flex,
    input::{InputEvent, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::curl;
use reqlo_core::model::{ApiRequest, BodyType};
use rust_i18n::t;

use crate::theme::method_color;

const PLACEHOLDER: &str = "curl -X POST https://api.example.com/users \\\n  -H 'Content-Type: application/json' \\\n  -d '{\"name\": \"Ann\"}'";

pub struct CurlImport {
    input: Entity<TextareaState>,
    _subscription: Subscription,
}

impl CurlImport {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(PLACEHOLDER).rows(8));
        let subscription = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        Self { input, _subscription: subscription }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    /// The request the pasted command makes, if it is a cURL command with a URL.
    pub fn parsed(&self, cx: &App) -> Option<ApiRequest> {
        let text = self.input.read(cx).value();
        if !curl::looks_like_curl(&text) {
            return None;
        }
        Some(curl::parse(&text)).filter(|r| !r.url.is_empty())
    }
}

/// What the preview lists under the URL: "2 headers · JSON body, 18 bytes".
fn summary(r: &ApiRequest) -> String {
    let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut parts = Vec::new();
    if !r.headers.is_empty() {
        parts.push(plural(r.headers.len(), "header"));
    }
    match r.body_type {
        BodyType::None => {}
        BodyType::FormData => parts.push(plural(r.body_drafts.form_data.len(), "form field")),
        BodyType::UrlEncoded => parts.push(plural(r.body_drafts.url_encoded.len(), "url-encoded field")),
        other => parts.push(format!("{} body, {} bytes", other.label(), r.body.len())),
    }
    if matches!(r.auth.kind, reqlo_core::AuthType::Basic | reqlo_core::AuthType::Digest) {
        parts.push(format!("{} auth", r.auth.kind.label()));
    }
    parts.join(" · ")
}

impl Render for CurlImport {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.input.read(cx).value();
        let parsed = self.parsed(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let mono = theme.mono_font_family.clone();
        // Say why Import won't work, so a malformed paste doesn't look like a
        // broken button.
        let blocked = if text.trim().is_empty() || parsed.is_some() {
            None
        } else if !curl::looks_like_curl(&text) {
            Some("Doesn't look like a cURL command. Paste one that starts with curl.")
        } else {
            Some("Couldn't find a URL in this command.")
        };
        v_flex()
            .gap_3()
            .child(Textarea::new(&self.input).h(px(180.)).font_family(mono.clone()).accessibility_id("curl-text"))
            .when_some(parsed, |el, r| {
                let summary = summary(&r);
                el.child(
                    v_flex()
                        .id("curl-preview")
                        .gap_1()
                        .p_3()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted.opacity(0.3))
                        .child(div().text_xs().text_color(muted).child(t!("curl.preview").into_owned()))
                        .child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(method_color(r.method, cx))
                                        .child(r.method.as_str()),
                                )
                                .child(div().flex_1().truncate().font_family(mono).child(r.url)),
                        )
                        .when(!summary.is_empty(), |el| el.child(div().text_xs().text_color(muted).child(summary))),
                )
            })
            .when_some(blocked, |el, reason| el.child(div().text_xs().text_color(muted).child(reason)))
    }
}
