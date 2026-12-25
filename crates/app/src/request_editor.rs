//! The open request: method, URL, and its Params / Headers / Body / Auth tabs.

use gpui_kit::component::{
    ActiveTheme as _, IndexPath, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::{ApiRequest, Auth, BodyType, FormDataKind, FormDataRow, HttpMethod, Kv};

use crate::auth_editor::{AuthEditor, AuthEvent};
use crate::kv_editor::{KvEditor, KvEvent};
use crate::theme::method_color;

type Choice = SelectState<SearchableVec<SharedString>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabKind {
    Params,
    Headers,
    Body,
    Auth,
}

const TABS: [TabKind; 4] = [TabKind::Params, TabKind::Headers, TabKind::Body, TabKind::Auth];

pub struct RequestEditor {
    request: ApiRequest,
    tab: TabKind,
    name: Entity<InputState>,
    method: Entity<Choice>,
    url: Entity<InputState>,
    params: Entity<KvEditor>,
    headers: Entity<KvEditor>,
    body_type: Entity<Choice>,
    body_text: Entity<EditorState>,
    graphql_vars: Entity<EditorState>,
    url_encoded: Entity<KvEditor>,
    form_data: Entity<KvEditor>,
    auth: Entity<AuthEditor>,
    /// Headers and params inherited from the collection and folders, shown
    /// read-only under the request's own.
    inherited_headers: Vec<Kv>,
    inherited_params: Vec<Kv>,
    sending: bool,
    /// Suppresses change events while fields are being loaded.
    loading: bool,
    _subscriptions: Vec<Subscription>,
}

pub enum RequestEvent {
    Changed(Box<ApiRequest>),
    Send,
    Cancel,
    /// A cURL command was pasted into the URL field: replace the request
    /// with it.
    PasteCurl(String),
}

impl EventEmitter<RequestEvent> for RequestEditor {}

fn code_editor(window: &mut Window, cx: &mut Context<RequestEditor>) -> Entity<EditorState> {
    cx.new(|cx| EditorState::new(window, cx).language("json").line_number(true).soft_wrap(true))
}

impl RequestEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let methods: Vec<SharedString> = HttpMethod::ALL.iter().map(|m| m.as_str().into()).collect();
        let method = cx.new(|cx| SelectState::new(SearchableVec::new(methods), Some(IndexPath::new(0)), window, cx));
        let body_types: Vec<SharedString> = BodyType::ALL.iter().map(|b| b.label().into()).collect();
        let body_type =
            cx.new(|cx| SelectState::new(SearchableVec::new(body_types), Some(IndexPath::new(0)), window, cx));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Request name"));
        let url =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://api.example.com/users or {{baseUrl}}/users"));
        let params = cx.new(|cx| KvEditor::new("params", &[], "Parameter", "Value", window, cx));
        let headers = cx.new(|cx| KvEditor::new("headers", &[], "Header", "Value", window, cx));
        let url_encoded = cx.new(|cx| KvEditor::new("urlencoded", &[], "Field", "Value", window, cx));
        let form_data = cx.new(|cx| KvEditor::new("formdata", &[], "Field", "Value", window, cx));
        let body_text = code_editor(window, cx);
        let graphql_vars = code_editor(window, cx);
        let auth = cx.new(|cx| AuthEditor::new(true, window, cx));

        let mut subs = vec![
            cx.subscribe_in(&method, window, |this, _, event: &SelectEvent<SearchableVec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
                if let Some(m) = HttpMethod::parse(label) {
                    this.request.method = m;
                    this.changed(cx);
                }
            }),
            cx.subscribe_in(
                &body_type,
                window,
                |this, _, event: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                    let SelectEvent::Confirm(Some(label)) = event else { return };
                    if let Some(b) = BodyType::ALL.into_iter().find(|b| b.label() == label.as_ref()) {
                        this.sync_body_from_fields(cx);
                        this.request.body_type = b;
                        this.load_body_text(window, cx);
                        this.changed(cx);
                    }
                },
            ),
            cx.subscribe_in(&auth, window, |this, _, _: &AuthEvent, _, cx| this.changed(cx)),
        ];
        for input in [&name, &url] {
            subs.push(cx.subscribe_in(input, window, |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => this.changed(cx),
                InputEvent::PressEnter { .. } => cx.emit(RequestEvent::Send),
                _ => {}
            }));
        }
        for kv in [&params, &headers, &url_encoded, &form_data] {
            subs.push(cx.subscribe_in(kv, window, |this, _, _: &KvEvent, _, cx| this.changed(cx)));
        }
        for editor in [&body_text, &graphql_vars] {
            subs.push(cx.subscribe_in(editor, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.changed(cx);
                }
            }));
        }

        Self {
            request: ApiRequest::default(),
            tab: TabKind::Params,
            name,
            method,
            url,
            params,
            headers,
            body_type,
            body_text,
            graphql_vars,
            url_encoded,
            form_data,
            auth,
            inherited_headers: Vec::new(),
            inherited_params: Vec::new(),
            sending: false,
            loading: false,
            _subscriptions: subs,
        }
    }

    pub fn load(
        &mut self,
        request: &ApiRequest,
        inherited: (Vec<Kv>, Vec<Kv>),
        auth_from: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.loading = true;
        self.request = request.clone();
        (self.inherited_headers, self.inherited_params) = inherited;
        self.name.update(cx, |s, cx| s.set_value(request.name.clone(), window, cx));
        self.url.update(cx, |s, cx| s.set_value(request.url.clone(), window, cx));
        let m = HttpMethod::ALL.iter().position(|m| *m == request.method);
        self.method.update(cx, |s, cx| s.set_selected_index(m.map(IndexPath::new), window, cx));
        let b = BodyType::ALL.iter().position(|b| *b == request.body_type);
        self.body_type.update(cx, |s, cx| s.set_selected_index(b.map(IndexPath::new), window, cx));
        self.params.update(cx, |s, cx| s.set_items(&request.query_params, window, cx));
        self.headers.update(cx, |s, cx| s.set_items(&request.headers, window, cx));
        self.url_encoded.update(cx, |s, cx| s.set_items(&request.body_drafts.url_encoded, window, cx));
        let text_rows: Vec<Kv> = request
            .body_drafts
            .form_data
            .iter()
            .filter(|r| r.kind == FormDataKind::Text)
            .map(|r| Kv {
                id: r.id.clone(),
                key: r.key.clone(),
                value: r.value.clone(),
                enabled: r.enabled,
                secret: None,
            })
            .collect();
        self.form_data.update(cx, |s, cx| s.set_items(&text_rows, window, cx));
        let vars = request.body_drafts.graphql.variables.clone();
        self.graphql_vars.update(cx, |s, cx| s.set_value(vars, window, cx));
        self.load_body_text(window, cx);
        self.auth.update(cx, |s, cx| s.set_auth(&request.auth, auth_from, window, cx));
        self.loading = false;
        cx.notify();
    }

    pub fn set_sending(&mut self, sending: bool, cx: &mut Context<Self>) {
        self.sending = sending;
        cx.notify();
    }

    fn load_body_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = &self.request.body_drafts;
        let (text, lang) = match self.request.body_type {
            BodyType::Json => (d.json.clone(), "json"),
            BodyType::Xml => (d.xml.clone(), "xml"),
            BodyType::Raw => (d.raw.clone(), "text"),
            BodyType::Graphql => (d.graphql.query.clone(), "graphql"),
            _ => return,
        };
        let _ = lang;
        let was_loading = std::mem::replace(&mut self.loading, true);
        self.body_text.update(cx, |s, cx| s.set_value(text, window, cx));
        self.loading = was_loading;
    }

    /// Copies the shared body editor's text into the draft of the body type
    /// it was showing.
    fn sync_body_from_fields(&mut self, cx: &App) {
        let text = self.body_text.read(cx).value().to_string();
        let d = &mut self.request.body_drafts;
        match self.request.body_type {
            BodyType::Json => d.json = text,
            BodyType::Xml => d.xml = text,
            BodyType::Raw => d.raw = text,
            BodyType::Graphql => d.graphql.query = text,
            _ => {}
        }
    }

    /// The request as currently edited.
    pub fn collect(&mut self, cx: &App) -> ApiRequest {
        self.sync_body_from_fields(cx);
        let r = &mut self.request;
        r.name = self.name.read(cx).value().to_string();
        r.url = self.url.read(cx).value().to_string();
        r.query_params = self.params.read(cx).items(cx);
        r.headers = self.headers.read(cx).items(cx);
        r.body_drafts.url_encoded = self.url_encoded.read(cx).items(cx);
        r.body_drafts.graphql.variables = self.graphql_vars.read(cx).value().to_string();
        // File rows aren't editable here yet; keep them as they were.
        let files: Vec<FormDataRow> =
            r.body_drafts.form_data.iter().filter(|row| row.kind == FormDataKind::File).cloned().collect();
        let mut rows: Vec<FormDataRow> = self
            .form_data
            .read(cx)
            .items(cx)
            .into_iter()
            .map(|kv| FormDataRow {
                id: kv.id,
                key: kv.key,
                value: kv.value,
                enabled: kv.enabled,
                ..FormDataRow::default()
            })
            .collect();
        rows.extend(files);
        r.body_drafts.form_data = rows;
        let auth: Auth = self.auth.read(cx).auth();
        r.auth = Auth { oauth2: r.auth.oauth2.take().filter(|_| auth.kind == reqlo_core::AuthType::Oauth2), ..auth };
        r.updated_at = reqlo_core::now_ms();
        r.clone()
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let request = self.collect(cx);
        cx.emit(RequestEvent::Changed(Box::new(request)));
        cx.notify();
    }

    fn render_inherited(&self, rows: &[Kv], cx: &App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        v_flex().when(!rows.is_empty(), |el| {
            el.mt_3()
                .gap_1()
                .child(div().text_xs().text_color(muted).child("Inherited from the collection and folders"))
                .children(rows.iter().map(|kv| {
                    h_flex()
                        .gap_2()
                        .px_1()
                        .text_sm()
                        .text_color(muted)
                        .child(div().w(px(22.)))
                        .child(div().flex_1().child(kv.key.clone()))
                        .child(div().flex_1().child(if kv.is_secret() {
                            "••••••".to_string()
                        } else {
                            kv.value.clone()
                        }))
                        .child(div().w(px(28.)))
                }))
        })
    }

    fn render_body(&self, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: &'static str| div().py_2().text_sm().text_color(muted).child(text).into_any_element();
        let body = match self.request.body_type {
            BodyType::None => note("This request has no body."),
            BodyType::Json | BodyType::Xml | BodyType::Raw => Editor::new(&self.body_text).h_full().into_any_element(),
            BodyType::Graphql => v_flex()
                .size_full()
                .gap_2()
                .child(div().text_xs().text_color(muted).child("Query"))
                .child(div().flex_1().min_h(px(120.)).child(Editor::new(&self.body_text).h_full()))
                .child(div().text_xs().text_color(muted).child("Variables (JSON)"))
                .child(div().h(px(120.)).child(Editor::new(&self.graphql_vars).h_full()))
                .into_any_element(),
            BodyType::UrlEncoded => self.url_encoded.clone().into_any_element(),
            BodyType::FormData => {
                let files = self.request.body_drafts.form_data.iter().filter(|r| r.kind == FormDataKind::File).count();
                v_flex()
                    .child(self.form_data.clone())
                    .when(files > 0, |el| {
                        el.child(
                            div()
                                .pt_2()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("{files} file field(s) are kept and sent as they were imported.")),
                        )
                    })
                    .into_any_element()
            }
            BodyType::Binary => match &self.request.body_drafts.binary.file {
                Some(f) => {
                    div().py_2().text_sm().child(format!("File: {} ({} bytes)", f.name, f.size)).into_any_element()
                }
                None => note("No file attached."),
            },
        };
        let method_note = (!self.request.method.allows_body() && self.request.body_type != BodyType::None).then(|| {
            div()
                .text_xs()
                .text_color(cx.theme().warning)
                .child(format!("{} requests don't send a body.", self.request.method.as_str()))
        });
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().w(px(160.)).child(Select::new(&self.body_type).small().id("body-type")))
                    .children(method_note),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

impl Render for RequestEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let selected = TABS.iter().position(|t| *t == self.tab).unwrap_or(0);
        let count = |n: usize| if n > 0 { format!(" {n}") } else { String::new() };
        let params_n = self.request.query_params.iter().filter(|k| k.enabled && !k.key.is_empty()).count();
        let headers_n = self.request.headers.iter().filter(|k| k.enabled && !k.key.is_empty()).count();
        let content: AnyElement = match self.tab {
            TabKind::Params => v_flex()
                .child(self.params.clone())
                .child(self.render_inherited(&self.inherited_params, cx))
                .into_any_element(),
            TabKind::Headers => v_flex()
                .child(self.headers.clone())
                .child(self.render_inherited(&self.inherited_headers, cx))
                .into_any_element(),
            TabKind::Body => self.render_body(cx),
            TabKind::Auth => self.auth.clone().into_any_element(),
        };

        v_flex()
            .size_full()
            .child(h_flex().px_3().pt_3().pb_1().child(Input::new(&self.name).appearance(false).small()))
            .child(
                h_flex()
                    .px_3()
                    .gap_2()
                    .child(
                        div()
                            .w(px(110.))
                            .text_color(method_color(self.request.method, cx))
                            .child(Select::new(&self.method).small().id("method")),
                    )
                    .child(div().flex_1().child(Input::new(&self.url).small().id("url").on_paste({
                        let this = cx.entity().downgrade();
                        move |item, _, cx| {
                            // A plain URL pastes as text, as usual.
                            let Some(text) = item.text().filter(|t| reqlo_core::curl::looks_like_curl(t)) else {
                                return false;
                            };
                            if reqlo_core::curl::parse(&text).url.is_empty() {
                                return false;
                            }
                            this.update(cx, |_, cx| cx.emit(RequestEvent::PasteCurl(text))).is_ok()
                        }
                    })))
                    .child(if self.sending {
                        Button::new("cancel")
                            .small()
                            .label("Cancel")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEvent::Cancel)))
                    } else {
                        Button::new("send")
                            .primary()
                            .small()
                            .label("Send")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEvent::Send)))
                    }),
            )
            .child(
                div().px_3().pt_2().child(
                    TabBar::new("request-tabs")
                        .small()
                        .selected_index(selected)
                        .children([
                            Tab::new().label(format!("Params{}", count(params_n))),
                            Tab::new().label(format!("Headers{}", count(headers_n))),
                            Tab::new().label("Body"),
                            Tab::new().label("Auth"),
                        ])
                        .on_click(cx.listener(|this, ix: &usize, _, cx| {
                            this.tab = TABS[*ix];
                            cx.notify();
                        })),
                ),
            )
            .child(
                div()
                    .id("request-tab-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(theme.border)
                    .p_3()
                    .child(content),
            )
    }
}
