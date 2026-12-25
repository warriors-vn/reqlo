//! The last response: status line, body and headers.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Search},
    notification::Notification,
    spinner::Spinner,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::{prelude::*, *};

use crate::net::Response;
use crate::theme::{format_bytes, format_duration, status_color};

impl ResponseView {
    /// Opens the body's search panel, showing the body first if need be.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.response else { return };
        if r.error.is_some() || r.body.is_empty() {
            return;
        }
        if self.tab != 0 {
            self.tab = 0;
            cx.notify();
            cx.on_next_frame(window, |this, window, cx| this.open_search(window, cx));
        } else {
            self.open_search(window, cx);
        }
    }

    /// Writes the body as received, not as shown, to a file the user picks.
    fn save_to_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.response else { return };
        let disposition =
            r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-disposition")).map(|(_, v)| v.as_str());
        let name = reqlo_core::file::download_name(disposition, r.content_type());
        let body = r.body.clone();
        let dir = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let dir = [dir.join("Downloads"), dir].into_iter().find(|d| d.is_dir()).unwrap_or_default();
        let target = crate::files::save_path(&dir, &name, cx);
        cx.spawn_in(window, async move |_, cx| {
            let Some(path) = target.await else { return };
            let result = std::fs::write(&path, body);
            let _ = cx.update(|window, cx| match result {
                Ok(()) => window
                    .push_notification(Notification::success(format!("Saved the response to {}.", path.display())), cx),
                Err(e) => window.push_notification(Notification::error(format!("Couldn't save the response: {e}")), cx),
            });
        })
        .detach();
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.body.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        handle.dispatch_action(&Search, window, cx);
    }
}

pub struct ResponseView {
    response: Option<Response>,
    sending: bool,
    tab: usize,
    body: Entity<EditorState>,
    /// Whether "Save as mock" is offered: only for the open request's own
    /// response, not a history entry's.
    mockable: bool,
}

pub enum ResponseEvent {
    /// Make this response the request's mock.
    SaveAsMock { status: u16, content_type: String, body: String },
}

impl EventEmitter<ResponseEvent> for ResponseView {}

/// Why `response` can't become a mock, if it can't.
pub fn mock_problem(response: &Response) -> Option<&'static str> {
    let ct = response.content_type().to_ascii_lowercase();
    if response.error.is_some() || response.status == 0 {
        Some("This send didn't get a real response to save.")
    } else if ct.contains("event-stream") {
        Some("A streamed (SSE) response has no single body to replay.")
    } else if response.truncated {
        Some("This response is too large to save in full.")
    } else if std::str::from_utf8(&response.body).is_err()
        || ["image/", "audio/", "video/", "application/pdf", "application/octet-stream"]
            .iter()
            .any(|t| ct.starts_with(t))
    {
        Some("Mock bodies are text only.")
    } else {
        None
    }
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

/// The highlighting for a response body, from its Content-Type, or from the
/// text itself when the server didn't say.
pub fn language_for(response: &Response, shown: &str) -> &'static str {
    language_for_type(response.content_type(), shown)
}

/// The highlighting for `shown`, said to be of `content_type`.
pub fn language_for_type(content_type: &str, shown: &str) -> &'static str {
    let ct = content_type.to_ascii_lowercase();
    let start = shown.trim_start();
    if ct.contains("json") || (!ct.contains("html") && start.starts_with(['{', '['])) {
        "json"
    } else if ct.contains("html") {
        "html"
    } else if ct.contains("xml") || start.starts_with("<?xml") {
        "xml"
    } else if ct.contains("javascript") || ct.contains("ecmascript") {
        "javascript"
    } else if ct.contains("css") {
        "css"
    } else if ct.contains("yaml") {
        "yaml"
    } else if ct.contains("graphql") {
        "graphql"
    } else {
        "text"
    }
}

impl ResponseView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let body = cx.new(|cx| EditorState::new(window, cx).language("json").line_number(true).soft_wrap(true));
        Self { response: None, sending: false, tab: 0, body, mockable: false }
    }

    pub fn mockable(mut self) -> Self {
        self.mockable = true;
        self
    }

    pub fn set_sending(&mut self, sending: bool, cx: &mut Context<Self>) {
        self.sending = sending;
        cx.notify();
    }

    pub fn set_response(&mut self, response: Option<Response>, window: &mut Window, cx: &mut Context<Self>) {
        let text = response.as_ref().map(display_body).unwrap_or_default();
        let language = response.as_ref().map_or("text", |r| language_for(r, &text));
        self.body.update(cx, |s, cx| {
            s.set_highlighter(language, cx);
            s.set_value(text, window, cx)
        });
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
            .when(r.truncated, |el| el.child(div().text_color(theme.warning).child("Body truncated for display")))
            .when(r.mocked, |el| {
                el.child(
                    div()
                        .px_1p5()
                        .rounded_sm()
                        .text_xs()
                        .bg(theme.warning.opacity(0.15))
                        .text_color(theme.warning)
                        .child("Mocked"),
                )
            });
        let find = (r.error.is_none() && !r.body.is_empty()).then(|| {
            Button::new("find-in-response")
                .small()
                .ghost()
                .icon(IconName::Search)
                .tooltip("Find in response (Ctrl+F)")
                .on_click(cx.listener(|this, _, window, cx| this.find(window, cx)))
        });
        let download = (r.error.is_none() && r.status > 0).then(|| {
            Button::new("save-response")
                .small()
                .ghost()
                .icon(Icon::new(gpui_kit::assets::IconName::Download))
                .tooltip(if r.truncated {
                    "Save the body to a file (only the part that was kept)"
                } else {
                    "Save the body to a file"
                })
                .on_click(cx.listener(|this, _, window, cx| this.save_to_file(window, cx)))
        });
        let save_mock = (self.mockable && !r.mocked).then(|| {
            let problem = mock_problem(r);
            Button::new("save-as-mock")
                .small()
                .ghost()
                .label("Save as mock")
                .disabled(problem.is_some())
                .tooltip(problem.unwrap_or("Make this response the request's mock"))
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(r) = &this.response else { return };
                    cx.emit(ResponseEvent::SaveAsMock {
                        status: r.status,
                        content_type: r.content_type().to_owned(),
                        body: String::from_utf8_lossy(&r.body).into_owned(),
                    });
                }))
        });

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
                    h_flex().gap_2().px_3().children(find).children(download).children(save_mock).child(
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

#[cfg(test)]
mod tests {
    use super::{language_for, mock_problem};
    use crate::net::Response;

    fn response(content_type: Option<&str>) -> Response {
        Response {
            headers: content_type.map(|ct| ("Content-Type".to_string(), ct.to_string())).into_iter().collect(),
            ..Response::default()
        }
    }

    #[test]
    fn picks_highlighting_from_the_content_type() {
        let cases = [
            (Some("application/json; charset=utf-8"), "", "json"),
            (Some("application/problem+json"), "", "json"),
            (Some("text/html"), "<!doctype html>", "html"),
            (Some("application/xml"), "", "xml"),
            (Some("application/atom+xml"), "", "xml"),
            (Some("text/javascript"), "", "javascript"),
            (Some("text/plain"), "hello", "text"),
            (None, "  {\"a\": 1}", "json"),
            (None, "<?xml version=\"1.0\"?><a/>", "xml"),
            (None, "plain", "text"),
        ];
        for (ct, body, want) in cases {
            assert_eq!(language_for(&response(ct), body), want, "{ct:?} {body:?}");
        }
    }

    #[test]
    fn only_a_whole_text_response_can_become_a_mock() {
        let ok = Response { status: 200, body: b"{}".to_vec(), ..response(Some("application/json")) };
        assert_eq!(mock_problem(&ok), None);
        let failed = Response { error: Some("refused".into()), ..Response::default() };
        assert!(mock_problem(&failed).is_some());
        assert!(mock_problem(&Response { truncated: true, ..ok.clone() }).is_some());
        assert!(mock_problem(&Response { status: 200, ..response(Some("image/png")) }).is_some());
        assert!(mock_problem(&Response { body: vec![0xff, 0xfe], ..ok.clone() }).is_some());
        assert!(mock_problem(&Response { status: 200, ..response(Some("text/event-stream")) }).is_some());
    }
}
