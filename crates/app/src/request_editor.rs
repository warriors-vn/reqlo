//! The open request: method, URL, and its Params / Headers / Body / Auth /
//! Extract / Scripts / Tests / Mock / Docs tabs; for a WebSocket, Params / Headers /
//! Auth / Message / Docs.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, IndexPath, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    popover::Popover,
    select::{SearchableVec, Select, SelectEvent, SelectState},
    tab::{Tab, TabBar},
    v_flex,
};
use rust_i18n::t;
use std::collections::HashMap;
use std::rc::Rc;

use crate::gql_complete::{GqlCompletions, SharedSchema};
use reqlo_core::graphql_schema::Schema;

use crate::assets::Ph;

use gpui_kit::{prelude::*, *};
use reqlo_core::check;
use reqlo_core::file;
use reqlo_core::model::{
    ApiRequest, Auth, BodyType, ExtractRule, HttpMethod, HttpVersion, Kv, Protocol, ScriptConfig, WsContentType,
    WsMessageDraft,
};
use reqlo_core::script::{LogLevel, Outcome as ScriptOutcome};
use reqlo_core::url_query;

use crate::assertion_editor::{AssertionEditor, AssertionEvent, Received};

use crate::auth_editor::{AuthEditor, AuthEvent};
use crate::docs_view::{DocsEvent, DocsView};
use crate::form_editor::{FormEditor, FormEvent};
use crate::kv_editor::{KvEditor, KvEvent};
use crate::theme::{format_bytes, request_badge};
use crate::var_suggest::VarSuggest;
use crate::ws_console::WsStatus;

type Choice = SelectState<SearchableVec<SharedString>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabKind {
    Params,
    Headers,
    Body,
    Auth,
    Extract,
    Scripts,
    Tests,
    Mock,
    Message,
    /// A gRPC call's .proto files, method and message.
    Grpc,
    Docs,
}

const TABS: [TabKind; 9] = [
    TabKind::Params,
    TabKind::Headers,
    TabKind::Body,
    TabKind::Auth,
    TabKind::Extract,
    TabKind::Scripts,
    TabKind::Tests,
    TabKind::Mock,
    TabKind::Docs,
];

/// A handshake has no body, and nothing to extract from or test.
const WS_TABS: [TabKind; 5] = [TabKind::Params, TabKind::Headers, TabKind::Auth, TabKind::Message, TabKind::Docs];

/// The method list's last entries, which make the request a WebSocket or
/// a gRPC call.
const WS_CHOICE: &str = "WS";
const GRPC_CHOICE: &str = "gRPC";
/// A WebSocket that speaks Socket.IO.
const SIO_CHOICE: &str = "Socket.IO";
const SIO_URL_HINT: &str = "http://localhost:3000/chat or {{sioUrl}}";
const MQTT_CHOICE: &str = "MQTT";
const MQTT_URL_HINT: &str = "mqtt://localhost:1883 or {{broker}}";

/// A call has a message instead of a body, and metadata for headers.
const GRPC_TABS: [TabKind; 4] = [TabKind::Grpc, TabKind::Headers, TabKind::Auth, TabKind::Docs];
const GRPC_URL_HINT: &str = "localhost:50051 or grpcs://api.example.com";

const HTTP_URL_HINT: &str = "https://api.example.com/users or {{baseUrl}}/users";
const WS_URL_HINT: &str = "wss://example.com/socket or {{wsUrl}}";

/// Post-response scripts that draw the response in Visualize: the menu
/// label's key, then the code added.
const VISUAL_EXAMPLES: &[(&str, &str)] = &[
    (
        "request.visual_table",
        "// The response as a table in Visualize. Columns are optional.\nvisualize.table(response.json(), { title: \"Rows\" });",
    ),
    (
        "request.visual_bar",
        "// A bar per row: x names it, y is its height.\nvisualize.bar(response.json(), { x: \"name\", y: \"count\", title: \"Count by name\" });",
    ),
    (
        "request.visual_line",
        "// A point per row, left to right.\nvisualize.line(response.json(), { x: \"date\", y: \"value\", title: \"Over time\" });",
    ),
    (
        "request.visual_pie",
        "// A slice per key of an object of numbers, or per row with x and y.\nvisualize.pie(response.json(), { x: \"status\", y: \"total\" });",
    ),
    (
        "request.visual_html",
        "// A page from a Handlebars template, as in Postman; it opens in the browser.\npm.visualizer.set(`\n<table border=\"1\" cellpadding=\"4\">\n  <tr>{{#each rows.0}}<th>{{@key}}</th>{{/each}}</tr>\n  {{#each rows}}<tr>{{#each this}}<td>{{this}}</td>{{/each}}</tr>{{/each}}\n</table>`, { rows: pm.response.json() });",
    ),
];

/// Which of a request's two scripts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Pre,
    Post,
}

pub struct RequestEditor {
    request: ApiRequest,
    tab: TabKind,
    /// Only the URL row and tab names show, to give the response room.
    collapsed: bool,
    name: Entity<InputState>,
    method: Entity<Choice>,
    url: Entity<InputState>,
    url_suggest: Entity<VarSuggest>,
    params: Entity<KvEditor>,
    headers: Entity<KvEditor>,
    body_type: Entity<Choice>,
    body_text: Entity<EditorState>,
    graphql_vars: Entity<EditorState>,
    operation_name: Entity<InputState>,
    /// Whether the body editors wrap long lines.
    wrap: bool,
    url_encoded: Entity<KvEditor>,
    form_data: Entity<FormEditor>,
    auth: Entity<AuthEditor>,
    extracts: Entity<KvEditor>,
    assertions: Entity<AssertionEditor>,
    pre_script: Entity<EditorState>,
    post_script: Entity<EditorState>,
    docs: Entity<DocsView>,
    subprotocols: Entity<InputState>,
    sio_path: Entity<InputState>,
    sio_auth: Entity<InputState>,
    sio_listen: Entity<InputState>,
    mqtt_client_id: Entity<InputState>,
    mqtt_topics: Entity<InputState>,
    mock_status: Entity<InputState>,
    mock_content_type: Entity<InputState>,
    mock_delay: Entity<InputState>,
    /// The name of the example the mock is.
    mock_name: Entity<InputState>,
    mock_body: Entity<EditorState>,
    /// Milliseconds; empty for none.
    timeout: Entity<InputState>,
    ws_drafts: Entity<KvEditor>,
    ws_status: WsStatus,
    /// The requests this one may send first, as (id, label).
    send_first: Vec<(String, String)>,
    grpc_message: Entity<EditorState>,
    grpc_method: Entity<Choice>,
    /// What the request's .proto files offer, or why they don't compile.
    grpc_methods: Result<Vec<reqlo_core::grpc::Method>, String>,
    /// What each script did the last time it ran.
    script_runs: [Option<ScriptOutcome>; 2],
    /// The last response to this request, for the Extract and Tests tabs.
    last: Option<Rc<Received>>,
    /// Headers and params inherited from the collection and folders, shown
    /// read-only under the request's own.
    inherited_headers: Vec<Kv>,
    inherited_params: Vec<Kv>,
    sending: bool,
    /// Set while the URL bar and Params table update each other.
    syncing_query: bool,
    /// Fetched GraphQL schemas by request id.
    schemas: HashMap<String, SchemaState>,
    /// The open request's schema, which the query editor completes from.
    gql_schema: SharedSchema,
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
    /// Show the request as code to copy.
    ShowCode,
    /// Fold the tab content away, or bring it back.
    Collapse(bool),
    /// Ask the endpoint for its GraphQL schema, for completion.
    FetchSchema,
}

/// Where a request's GraphQL schema stands; kept for the session only.
#[derive(Clone)]
pub enum SchemaState {
    Loading,
    Ready(Rc<Schema>),
    Failed(String),
}

impl EventEmitter<RequestEvent> for RequestEditor {}

fn code_editor(window: &mut Window, cx: &mut Context<RequestEditor>) -> Entity<EditorState> {
    cx.new(|cx| EditorState::new(window, cx).language("json").line_number(true).soft_wrap(true))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Success,
    Neutral,
    Danger,
}

/// A badge saying whether `editor` holds JSON, and why not.
fn json_check(
    editor: &Entity<EditorState>,
    ok: &'static str,
    bad: &'static str,
    cx: &App,
) -> (Tone, &'static str, Option<String>) {
    let text = editor.read(cx).value();
    if text.trim().is_empty() {
        return (Tone::Neutral, "Empty", None);
    }
    match reqlo_core::json_text::problem(&text) {
        None => (Tone::Success, ok, None),
        Some(why) => (Tone::Danger, bad, Some(why)),
    }
}

/// A code editor under a bar naming its language, with its check and
/// buttons.
fn code_pane(
    lang: &'static str,
    check: Option<(Tone, &'static str, Option<String>)>,
    action: Option<AnyElement>,
    wrap: Option<AnyElement>,
    editor: &Entity<EditorState>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let badge = check.map(|(tone, label, detail)| {
        let color = match tone {
            Tone::Success => theme.success,
            Tone::Danger => theme.danger,
            Tone::Neutral => theme.muted_foreground,
        };
        h_flex()
            .gap_2()
            .min_w_0()
            .child(div().px_2().rounded_full().text_xs().bg(color.opacity(0.12)).text_color(color).child(label))
            .children(detail.map(|d| div().text_xs().text_color(theme.muted_foreground).truncate().child(d)))
    });
    v_flex()
        .min_h_0()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
        .child(
            h_flex()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.muted.opacity(0.4))
                .child(
                    div()
                        .px_1p5()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(lang.to_uppercase()),
                )
                .children(badge)
                .child(div().flex_1())
                .children(action)
                .children(wrap),
        )
        .child(div().flex_1().min_h_0().child(Editor::new(editor).appearance(false).h_full()))
}

fn script_editor(placeholder: &str, window: &mut Window, cx: &mut Context<RequestEditor>) -> Entity<EditorState> {
    let placeholder = placeholder.to_owned();
    cx.new(|cx| {
        EditorState::new(window, cx).language("javascript").line_number(true).soft_wrap(true).placeholder(placeholder)
    })
}

impl RequestEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut methods: Vec<SharedString> = HttpMethod::ALL.iter().map(|m| m.as_str().into()).collect();
        methods.push(WS_CHOICE.into());
        methods.push(GRPC_CHOICE.into());
        methods.push(SIO_CHOICE.into());
        methods.push(MQTT_CHOICE.into());
        let method = cx.new(|cx| SelectState::new(SearchableVec::new(methods), Some(IndexPath::new(0)), window, cx));
        let body_types: Vec<SharedString> = BodyType::ALL.iter().map(|b| b.label().into()).collect();
        let body_type =
            cx.new(|cx| SelectState::new(SearchableVec::new(body_types), Some(IndexPath::new(0)), window, cx));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("request.name").into_owned()));
        let url = cx.new(|cx| InputState::new(window, cx).placeholder(HTTP_URL_HINT));
        let url_suggest = cx.new(|cx| VarSuggest::new(url.clone(), cx));
        let subprotocols = cx.new(|cx| InputState::new(window, cx).placeholder("graphql-transport-ws, json"));
        let sio_path = cx.new(|cx| InputState::new(window, cx).placeholder("/socket.io/"));
        let sio_auth = cx.new(|cx| InputState::new(window, cx).placeholder("{\"token\": \"{{token}}\"}"));
        let sio_listen = cx.new(|cx| InputState::new(window, cx).placeholder(t!("sio.listen_hint").into_owned()));
        let mqtt_client_id = cx.new(|cx| InputState::new(window, cx).placeholder("reqlo-1"));
        let mqtt_topics = cx.new(|cx| InputState::new(window, cx).placeholder(t!("mqtt.topics_hint").into_owned()));
        let mock_status = cx.new(|cx| InputState::new(window, cx).placeholder("200"));
        let mock_content_type = cx.new(|cx| InputState::new(window, cx).placeholder("application/json"));
        let mock_delay = cx.new(|cx| InputState::new(window, cx).placeholder("0"));
        let mock_name = cx.new(|cx| InputState::new(window, cx).placeholder(t!("request.example_name").into_owned()));
        let timeout = cx.new(|cx| InputState::new(window, cx).placeholder(t!("request.no_timeout").into_owned()));
        let mock_body = code_editor(window, cx);
        let grpc_message = code_editor(window, cx);
        let grpc_method =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<SharedString>::new()), None, window, cx));
        let ws_drafts = cx.new(|cx| {
            KvEditor::new("ws-drafts", &[], "Subscribe", "{\"type\":\"subscribe\"}", window, cx)
                .columns(t!("words.name").into_owned(), t!("words.message").into_owned())
                .without_toggles()
        });
        let params = cx.new(|cx| {
            KvEditor::new("params", &[], &t!("words.parameter"), &t!("words.value"), window, cx).bulk_editable()
        });
        let headers = cx.new(|cx| {
            KvEditor::new("headers", &[], &t!("words.header"), &t!("words.value"), window, cx).bulk_editable()
        });
        let url_encoded =
            cx.new(|cx| KvEditor::new("urlencoded", &[], &t!("form.field"), &t!("words.value"), window, cx));
        let form_data = cx.new(|cx| FormEditor::new(window, cx));
        let body_text = code_editor(window, cx);
        let gql_schema = SharedSchema::default();
        let provider = GqlCompletions { schema: gql_schema.clone() };
        body_text.update(cx, |s, _| s.lsp_mut().completion_provider = Some(Rc::new(provider)));
        let graphql_vars = code_editor(window, cx);
        let operation_name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("request.operation_name").into_owned()));
        let auth = cx.new(|cx| AuthEditor::new(true, window, cx));
        let extracts = cx.new(|cx| {
            KvEditor::new("extracts", &[], "data.token", "TOKEN", window, cx)
                .columns(t!("words.json_path").into_owned(), t!("words.variable").into_owned())
        });
        let assertions = cx.new(|_| AssertionEditor::new());
        let pre_script = script_editor(
            "// Runs before sending. Read request.url, request.headers, environment.\n\
             // environment.ts = Date.now();\n\
             // return { headers: { \"X-Signature\": crypto.hmacSha256(\"secret\", request.body) } };\n\
             // Also: crypto.sha256/sha1/sha512/md5, base64Encode/Decode, btoa, atob, uuid().\n\
             // Postman scripts run too: pm.request.headers.add(...), pm.environment.set(...).",
            window,
            cx,
        );
        let post_script = script_editor(
            "// Runs after the response arrives.\n\
             // test(\"is ok\", () => expect(response.status).toBe(200));\n\
             // environment.token = response.json().token;\n\
             // Or as in Postman: pm.test(\"ok\", () => pm.response.to.have.status(200));",
            window,
            cx,
        );

        let docs = cx.new(|cx| DocsView::new(window, cx));

        let mut subs = vec![
            cx.subscribe(&docs, |this, docs, _: &DocsEvent, cx| {
                this.request.docs = docs.read(cx).text(cx);
                this.changed(cx);
            }),
            cx.subscribe_in(
                &method,
                window,
                |this, _, event: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                    let SelectEvent::Confirm(Some(label)) = event else { return };
                    if [WS_CHOICE, SIO_CHOICE, MQTT_CHOICE].contains(&label.as_ref()) {
                        this.request.protocol = Protocol::Websocket;
                        this.request.websocket.socket_io.enabled = label.as_ref() == SIO_CHOICE;
                        this.request.websocket.mqtt.enabled = label.as_ref() == MQTT_CHOICE;
                    } else if label.as_ref() == GRPC_CHOICE {
                        if this.request.protocol != Protocol::Grpc {
                            this.sync_body_from_fields(cx);
                            this.request.protocol = Protocol::Grpc;
                            this.load_grpc(window, cx);
                        }
                    } else if let Some(m) = HttpMethod::parse(label) {
                        this.request.protocol = Protocol::Http;
                        this.request.method = m;
                    } else {
                        return;
                    }
                    this.sync_url_hint(window, cx);
                    this.changed(cx);
                },
            ),
            cx.subscribe_in(
                &body_type,
                window,
                |this, _, event: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                    let SelectEvent::Confirm(Some(label)) = event else { return };
                    if let Some(b) = BodyType::ALL.into_iter().find(|b| b.label() == label.as_ref()) {
                        this.sync_body_from_fields(cx);
                        this.request.body_type = b;
                        this.sync_schema();
                        this.load_body_text(window, cx);
                        this.changed(cx);
                    }
                },
            ),
            cx.subscribe_in(
                &grpc_method,
                window,
                |this, _, event: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                    let SelectEvent::Confirm(Some(label)) = event else { return };
                    let Ok(methods) = &this.grpc_methods else { return };
                    let Some(m) = methods.iter().find(|m| m.label() == label.as_ref()) else { return };
                    if m.path != this.request.grpc.method {
                        this.request.grpc.method = m.path.clone();
                        this.fill_grpc_sample(false, window, cx);
                        this.changed(cx);
                    }
                },
            ),
            cx.subscribe_in(&auth, window, |this, _, event: &AuthEvent, _, cx| {
                if let AuthEvent::Changed = event {
                    this.changed(cx)
                }
            }),
        ];
        for input in [
            &subprotocols,
            &sio_path,
            &sio_auth,
            &sio_listen,
            &mqtt_client_id,
            &mqtt_topics,
            &mock_status,
            &mock_content_type,
            &mock_delay,
            &mock_name,
            &timeout,
            &operation_name,
        ] {
            subs.push(cx.subscribe_in(input, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.changed(cx);
                }
            }));
        }
        // The URL bar and the Params table show one query: each follows the other.
        subs.push(cx.subscribe_in(&url, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Change = event {
                this.params_from_url(window, cx);
            }
        }));
        for (input, sends) in [(&name, false), (&url, true)] {
            subs.push(cx.subscribe_in(input, window, move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.switch_to_ws_if_asked(window, cx);
                    this.changed(cx)
                }
                // Enter in the URL sends; in the name it ends the rename.
                InputEvent::PressEnter { .. } if sends => cx.emit(RequestEvent::Send),
                InputEvent::PressEnter { .. } => this.focus_url(window, cx),
                _ => {}
            }));
        }
        subs.push(cx.subscribe_in(&form_data, window, |this, _, _: &FormEvent, _, cx| this.changed(cx)));
        subs.push(cx.subscribe_in(&assertions, window, |this, _, _: &AssertionEvent, _, cx| this.changed(cx)));
        subs.push(
            cx.subscribe_in(&params, window, |this, _, _: &KvEvent, window, cx| this.url_from_params(window, cx)),
        );
        for kv in [&params, &headers, &url_encoded, &extracts, &ws_drafts] {
            subs.push(cx.subscribe_in(kv, window, |this, _, _: &KvEvent, _, cx| this.changed(cx)));
        }
        for editor in [&body_text, &graphql_vars, &pre_script, &post_script, &mock_body, &grpc_message] {
            subs.push(cx.subscribe_in(editor, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.changed(cx);
                }
            }));
        }

        Self {
            request: ApiRequest::default(),
            tab: TabKind::Params,
            collapsed: false,
            name,
            method,
            url,
            url_suggest,
            params,
            headers,
            body_type,
            body_text,
            graphql_vars,
            operation_name,
            wrap: true,
            url_encoded,
            form_data,
            auth,
            extracts,
            assertions,
            pre_script,
            post_script,
            docs,
            subprotocols,
            sio_path,
            sio_auth,
            sio_listen,
            mqtt_client_id,
            mqtt_topics,
            mock_status,
            mock_content_type,
            mock_delay,
            mock_name,
            mock_body,
            timeout,
            ws_drafts,
            ws_status: WsStatus::Idle,
            send_first: Vec::new(),
            grpc_message,
            grpc_method,
            grpc_methods: Ok(Vec::new()),
            script_runs: [None, None],
            last: None,
            inherited_headers: Vec::new(),
            inherited_params: Vec::new(),
            sending: false,
            syncing_query: false,
            schemas: HashMap::new(),
            gql_schema,
            loading: false,
            _subscriptions: subs,
        }
    }

    /// Gives the query editor the open request's schema, when its body is
    /// GraphQL.
    fn sync_schema(&self) {
        let schema = match self.schemas.get(&self.request.id) {
            Some(SchemaState::Ready(s)) if self.request.body_type == BodyType::Graphql => Some(s.clone()),
            _ => None,
        };
        *self.gql_schema.borrow_mut() = schema;
    }

    pub fn set_schema(&mut self, request_id: &str, state: SchemaState, cx: &mut Context<Self>) {
        self.schemas.insert(request_id.to_owned(), state);
        self.sync_schema();
        cx.notify();
    }

    fn schema_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = Button::new("fetch-schema").ghost().xsmall().icon(Ph::TreeStructure);
        let button = match self.schemas.get(&self.request.id) {
            None => button
                .label(t!("request.fetch_schema").into_owned())
                .tooltip(t!("request.fetch_schema_hint").into_owned()),
            Some(SchemaState::Loading) => {
                button.label(t!("request.fetching").into_owned()).loading(true).disabled(true)
            }
            Some(SchemaState::Ready(s)) => button
                .label(t!("request.schema_loaded").into_owned())
                .tooltip(t!("request.schema_types", n = s.user_type_count()).into_owned()),
            Some(SchemaState::Failed(why)) => button.label(t!("request.retry_fetch").into_owned()).tooltip(why.clone()),
        };
        button.on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEvent::FetchSchema))).into_any_element()
    }

    /// Puts the cursor in the URL field, for a request just made.
    pub fn focus_url(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.url.update(cx, |s, cx| s.focus(window, cx));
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
        let same = self.request.id == request.id;
        self.request = request.clone();
        (self.inherited_headers, self.inherited_params) = inherited;
        self.name.update(cx, |s, cx| s.set_value(request.name.clone(), window, cx));
        // A query typed into the stored URL before the two were kept apart
        // joins the rows, so the URL keeps only the base.
        let (shown, params) = match request.protocol {
            Protocol::Http => {
                let shown = url_query::compose(&request.url, &request.query_params);
                let (_, rows) = url_query::split(&shown, &request.query_params);
                (shown, rows)
            }
            Protocol::Websocket | Protocol::Grpc => (request.url.clone(), request.query_params.clone()),
        };
        // The tab counts read the request, so it holds the rows shown.
        self.request.query_params = params.clone();
        self.url.update(cx, |s, cx| s.set_value(shown, window, cx));
        let m = match request.protocol {
            Protocol::Websocket if request.websocket.mqtt.enabled => Some(HttpMethod::ALL.len() + 3),
            Protocol::Websocket if request.websocket.socket_io.enabled => Some(HttpMethod::ALL.len() + 2),
            Protocol::Websocket => Some(HttpMethod::ALL.len()),
            Protocol::Grpc => Some(HttpMethod::ALL.len() + 1),
            Protocol::Http => HttpMethod::ALL.iter().position(|m| *m == request.method),
        };
        self.method.update(cx, |s, cx| s.set_selected_index(m.map(IndexPath::new), window, cx));
        let b = BodyType::ALL.iter().position(|b| *b == request.body_type);
        self.body_type.update(cx, |s, cx| s.set_selected_index(b.map(IndexPath::new), window, cx));
        self.params.update(cx, |s, cx| s.set_items(&params, window, cx));
        self.headers.update(cx, |s, cx| s.set_items(&request.headers, window, cx));
        self.url_encoded.update(cx, |s, cx| s.set_items(&request.body_drafts.url_encoded, window, cx));
        self.form_data.update(cx, |s, cx| s.set_items(&request.body_drafts.form_data, window, cx));
        let vars = request.body_drafts.graphql.variables.clone();
        self.graphql_vars.update(cx, |s, cx| s.set_value(vars, window, cx));
        let operation = request.body_drafts.graphql.operation_name.clone();
        self.operation_name.update(cx, |s, cx| s.set_value(operation, window, cx));
        self.sync_schema();
        self.load_body_text(window, cx);
        self.auth.update(cx, |s, cx| s.set_auth(&request.auth, auth_from, window, cx));
        let extracts: Vec<Kv> = request
            .extracts
            .iter()
            .map(|r| Kv {
                id: r.id.clone(),
                key: r.path.clone(),
                value: r.variable_name.clone(),
                enabled: r.enabled,
                secret: None,
            })
            .collect();
        self.extracts.update(cx, |s, cx| s.set_items(&extracts, window, cx));
        self.assertions.update(cx, |s, cx| s.set_items(&request.assertions, window, cx));
        let (pre, post) = (request.pre_request_script.source.clone(), request.post_response_script.source.clone());
        self.pre_script.update(cx, |s, cx| s.set_value(pre, window, cx));
        self.post_script.update(cx, |s, cx| s.set_value(post, window, cx));
        self.load_mock(window, cx);
        self.docs.update(cx, |d, cx| d.load(&request.docs, window, cx));
        let timeout = if request.timeout_ms > 0 { request.timeout_ms.to_string() } else { String::new() };
        self.timeout.update(cx, |s, cx| s.set_value(timeout, window, cx));
        let protocols = request.websocket.subprotocols.join(", ");
        self.subprotocols.update(cx, |s, cx| s.set_value(protocols, window, cx));
        let sio = request.websocket.socket_io.clone();
        self.sio_path.update(cx, |s, cx| s.set_value(sio.path, window, cx));
        self.sio_auth.update(cx, |s, cx| s.set_value(sio.auth, window, cx));
        self.sio_listen.update(cx, |s, cx| s.set_value(sio.listen.join(", "), window, cx));
        let mqtt = request.websocket.mqtt.clone();
        self.mqtt_client_id.update(cx, |s, cx| s.set_value(mqtt.client_id, window, cx));
        self.mqtt_topics.update(cx, |s, cx| s.set_value(mqtt.topics.join(", "), window, cx));
        let drafts: Vec<Kv> = request
            .websocket
            .message_drafts
            .iter()
            .map(|d| Kv { id: d.id.clone(), key: d.name.clone(), value: d.body.clone(), enabled: true, secret: None })
            .collect();
        self.ws_drafts.update(cx, |s, cx| s.set_items(&drafts, window, cx));
        self.load_grpc(window, cx);
        self.sync_url_hint(window, cx);
        if !same {
            self.script_runs = [None, None];
        }
        self.loading = false;
        cx.notify();
    }

    fn load_mock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mock = self.request.mock.clone();
        let was_loading = std::mem::replace(&mut self.loading, true);
        self.mock_status.update(cx, |s, cx| s.set_value(mock.status.to_string(), window, cx));
        self.mock_content_type.update(cx, |s, cx| s.set_value(mock.content_type.clone(), window, cx));
        let delay = if mock.delay_ms > 0 { mock.delay_ms.to_string() } else { String::new() };
        self.mock_delay.update(cx, |s, cx| s.set_value(delay, window, cx));
        let name = mock.active_example().map(|e| e.name.clone()).unwrap_or_default();
        self.mock_name.update(cx, |s, cx| s.set_value(name, window, cx));
        let language = crate::response_view::language_for_type(&mock.content_type, &mock.body);
        self.mock_body.update(cx, |s, cx| {
            s.set_highlighter(language, cx);
            s.set_value(mock.body.clone(), window, cx)
        });
        self.loading = was_loading;
    }

    /// Saves `response` as a new example and makes it the request's mock,
    /// keeping whether it's on and its delay. Shows the Mock tab, where the
    /// result is.
    pub fn save_as_mock(
        &mut self,
        status: u16,
        content_type: String,
        body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collect(cx);
        self.request.mock.add_example(status, content_type, body);
        self.load_mock(window, cx);
        self.tab = TabKind::Mock;
        self.changed(cx);
    }

    /// The response the Extract and Tests tabs preview against.
    pub fn set_last_response(&mut self, response: Option<&crate::net::Response>, cx: &mut Context<Self>) {
        self.last = response.map(|r| Rc::new(Received::of(r)));
        let last = self.last.clone();
        self.assertions.update(cx, |s, cx| s.set_last(last, cx));
        cx.notify();
    }

    /// What a script did when it last ran, for the Scripts and Tests tabs.
    pub fn set_script_run(&mut self, phase: Phase, outcome: Option<ScriptOutcome>, cx: &mut Context<Self>) {
        self.script_runs[phase as usize] = outcome;
        cx.notify();
    }

    /// The auth form, whose token buttons the workbench answers.
    pub fn auth_editor(&self) -> Entity<AuthEditor> {
        self.auth.clone()
    }

    pub fn set_ws_status(&mut self, status: WsStatus, cx: &mut Context<Self>) {
        self.ws_status = status;
        cx.notify();
    }

    fn is_ws(&self) -> bool {
        self.request.protocol == Protocol::Websocket
    }

    fn is_grpc(&self) -> bool {
        self.request.protocol == Protocol::Grpc
    }

    fn tabs(&self) -> &'static [TabKind] {
        match self.request.protocol {
            Protocol::Websocket => &WS_TABS,
            Protocol::Grpc => &GRPC_TABS,
            Protocol::Http => &TABS,
        }
    }

    /// Shows the request's message and the methods its .proto files offer.
    fn load_grpc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_loading = std::mem::replace(&mut self.loading, true);
        let message = self.request.body_drafts.json.clone();
        self.grpc_message.update(cx, |s, cx| s.set_value(message, window, cx));
        self.loading = was_loading;
        self.compile_grpc(window, cx);
    }

    fn compile_grpc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grpc_methods = if self.request.grpc.protos.is_empty() {
            Ok(Vec::new())
        } else {
            reqlo_core::grpc::compile(&self.request.grpc.protos).map(|pool| reqlo_core::grpc::methods(&pool))
        };
        let methods = self.grpc_methods.as_ref().map(|m| m.as_slice()).unwrap_or_default();
        let labels: Vec<SharedString> = methods.iter().map(|m| m.label().into()).collect();
        let selected = methods.iter().position(|m| m.path == self.request.grpc.method).map(IndexPath::new);
        self.grpc_method.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(labels), window, cx);
            s.set_selected_index(selected, window, cx);
        });
    }

    /// Puts a message with every field at its default in the editor; unless
    /// `always`, only over one with nothing typed.
    fn fill_grpc_sample(&mut self, always: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.grpc_message.read(cx).value().to_string();
        if !always && !matches!(current.split_whitespace().collect::<String>().as_str(), "" | "{}") {
            return;
        }
        let sample = reqlo_core::grpc::compile(&self.request.grpc.protos)
            .and_then(|pool| reqlo_core::grpc::sample(&pool, &self.request.grpc.method));
        if let Ok(sample) = sample {
            self.grpc_message.update(cx, |s, cx| s.set_value(sample, window, cx));
        }
    }

    fn choose_protos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = crate::files::pick(true, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(paths) = picked.await.filter(|p| !p.is_empty()) else { return };
            let read: Result<Vec<reqlo_core::ProtoFile>, String> = paths
                .iter()
                .map(|path| {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    std::fs::read_to_string(path)
                        .map(|source| reqlo_core::ProtoFile { name: name.clone(), source })
                        .map_err(|e| t!("notice.read_failed", path = name, error = e).into_owned())
                })
                .collect();
            let _ = this.update_in(cx, |this, window, cx| {
                match read {
                    Ok(protos) => {
                        this.request.grpc.protos = protos;
                        this.compile_grpc(window, cx);
                        if let Ok(methods) = &this.grpc_methods
                            && !methods.iter().any(|m| m.path == this.request.grpc.method)
                            && let Some(first) = methods.first()
                        {
                            this.request.grpc.method = first.path.clone();
                            this.compile_grpc(window, cx);
                        }
                        this.fill_grpc_sample(false, window, cx);
                    }
                    Err(e) => this.grpc_methods = Err(e),
                }
                this.changed(cx);
            });
        })
        .detach();
    }

    /// A ws:// or wss:// URL in an HTTP request means a WebSocket was meant,
    /// and grpc:// or grpcs:// a gRPC call.
    fn switch_to_ws_if_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.protocol != Protocol::Http {
            return;
        }
        let url = self.url.read(cx).value().trim_start().to_ascii_lowercase();
        if url.starts_with("grpc://") || url.starts_with("grpcs://") {
            self.sync_body_from_fields(cx);
            self.request.protocol = Protocol::Grpc;
            let ix = IndexPath::new(HttpMethod::ALL.len() + 1);
            self.method.update(cx, |s, cx| s.set_selected_index(Some(ix), window, cx));
            self.load_grpc(window, cx);
            self.sync_url_hint(window, cx);
        } else if ["mqtt://", "mqtts://"].iter().any(|s| url.starts_with(s)) {
            self.request.protocol = Protocol::Websocket;
            self.request.websocket.socket_io.enabled = false;
            self.request.websocket.mqtt.enabled = true;
            let ix = IndexPath::new(HttpMethod::ALL.len() + 3);
            self.method.update(cx, |s, cx| s.set_selected_index(Some(ix), window, cx));
            self.sync_url_hint(window, cx);
        } else if url.starts_with("ws://") || url.starts_with("wss://") {
            self.request.protocol = Protocol::Websocket;
            let ix = IndexPath::new(HttpMethod::ALL.len());
            self.method.update(cx, |s, cx| s.set_selected_index(Some(ix), window, cx));
            self.sync_url_hint(window, cx);
        }
    }

    fn sync_url_hint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hint = match self.request.protocol {
            Protocol::Websocket if self.request.websocket.mqtt.enabled => MQTT_URL_HINT,
            Protocol::Websocket if self.request.websocket.socket_io.enabled => SIO_URL_HINT,
            Protocol::Websocket => WS_URL_HINT,
            Protocol::Grpc => GRPC_URL_HINT,
            Protocol::Http => HTTP_URL_HINT,
        };
        self.url.update(cx, |s, cx| s.set_placeholder(hint, window, cx));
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
        let was_loading = std::mem::replace(&mut self.loading, true);
        self.body_text.update(cx, |s, cx| {
            s.set_highlighter(lang, cx);
            s.set_value(text, window, cx)
        });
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

    /// Follows a move in the sidebar, so the next save keeps the new place.
    pub fn set_place(&mut self, collection: Option<String>, folder: Option<String>, position: f64) {
        self.request.collection_id = collection;
        self.request.folder_id = folder;
        self.request.position = position;
    }

    /// Keeps a star given from the sidebar when the editor next saves.
    pub fn set_favorite(&mut self, favorite: Option<bool>) {
        self.request.favorite = favorite;
    }

    pub fn set_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        self.collapsed = collapsed;
        cx.notify();
    }

    /// The request's name field.
    pub fn name_input(&self) -> Entity<InputState> {
        self.name.clone()
    }

    /// The request as currently edited.
    pub fn collect(&mut self, cx: &App) -> ApiRequest {
        self.sync_body_from_fields(cx);
        let r = &mut self.request;
        r.name = self.name.read(cx).value().to_string();
        r.url = self.url.read(cx).value().to_string();
        if r.protocol == Protocol::Http {
            r.url = url_query::split(&r.url, &[]).0;
        }
        r.query_params = self.params.read(cx).items(cx);
        r.headers = self.headers.read(cx).items(cx);
        r.body_drafts.url_encoded = self.url_encoded.read(cx).items(cx);
        r.body_drafts.graphql.variables = self.graphql_vars.read(cx).value().to_string();
        r.body_drafts.graphql.operation_name = self.operation_name.read(cx).value().to_string();
        r.body_drafts.form_data = self.form_data.read(cx).items(cx);
        r.extracts = self
            .extracts
            .read(cx)
            .items(cx)
            .into_iter()
            .map(|kv| ExtractRule { id: kv.id, path: kv.key, variable_name: kv.value, enabled: kv.enabled })
            .collect();
        r.assertions = self.assertions.read(cx).items(cx);
        if r.protocol == Protocol::Grpc {
            r.body_drafts.json = self.grpc_message.read(cx).value().to_string();
        }
        r.websocket.subprotocols = self
            .subprotocols
            .read(cx)
            .value()
            .split(',')
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .collect();
        let sio = &mut r.websocket.socket_io;
        sio.path = self.sio_path.read(cx).value().trim().to_owned();
        sio.auth = self.sio_auth.read(cx).value().trim().to_owned();
        sio.listen = self
            .sio_listen
            .read(cx)
            .value()
            .split(',')
            .map(|e| e.trim().to_owned())
            .filter(|e| !e.is_empty())
            .collect();
        let mqtt = &mut r.websocket.mqtt;
        mqtt.client_id = self.mqtt_client_id.read(cx).value().trim().to_owned();
        mqtt.topics = self
            .mqtt_topics
            .read(cx)
            .value()
            .split(',')
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .collect();
        let previous = std::mem::take(&mut r.websocket.message_drafts);
        r.websocket.message_drafts = self
            .ws_drafts
            .read(cx)
            .items(cx)
            .into_iter()
            .map(|kv| {
                let content_type =
                    previous.iter().find(|d| d.id == kv.id).map(|d| d.content_type).unwrap_or_else(|| {
                        if kv.value.trim_start().starts_with(['{', '[']) {
                            WsContentType::Json
                        } else {
                            WsContentType::Text
                        }
                    });
                WsMessageDraft { id: kv.id, name: kv.key, content_type, body: kv.value }
            })
            .collect();
        let status = self.mock_status.read(cx).value().trim().parse::<u16>().ok();
        r.mock.status = status.filter(|s| (100..=999).contains(s)).unwrap_or(200);
        r.mock.content_type = self.mock_content_type.read(cx).value().trim().to_owned();
        r.mock.delay_ms = reqlo_core::runner::parse_delay(&self.mock_delay.read(cx).value());
        r.mock.body = self.mock_body.read(cx).value().to_string();
        let example_name = self.mock_name.read(cx).value().trim().to_owned();
        let active = r.mock.active.clone();
        if let Some(e) = r.mock.examples.iter_mut().find(|e| e.id == active)
            && !example_name.is_empty()
        {
            e.name = example_name;
        }
        r.mock.sync_active();
        r.timeout_ms = self.timeout.read(cx).value().trim().parse().unwrap_or(0);
        r.pre_request_script.source = self.pre_script.read(cx).value().to_string();
        r.post_response_script.source = self.post_script.read(cx).value().to_string();
        let auth: Auth = self.auth.read(cx).auth();
        r.auth = Auth { oauth2: auth.oauth2.clone().filter(|_| auth.kind == reqlo_core::AuthType::Oauth2), ..auth };
        r.updated_at = reqlo_core::now_ms();
        r.clone()
    }

    /// A timer that shows the timeout once one is set, opening a field for it.
    fn render_timeout(&self, cx: &App) -> AnyElement {
        let ms: u64 = self.timeout.read(cx).value().trim().parse().unwrap_or(0);
        let label = match ms {
            0 => None,
            ms if ms % 1000 == 0 => Some(format!("{}s", ms / 1000)),
            ms => Some(format!("{ms}ms")),
        };
        let input = self.timeout.clone();
        let muted = cx.theme().muted_foreground;
        Popover::new("timeout-popover")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("timeout")
                    .small()
                    .map(|b| if ms > 0 { b.outline() } else { b.ghost() })
                    .icon(Icon::new(Ph::Timer))
                    .when_some(label.clone(), |b, l| b.label(l))
                    .tooltip(match label {
                        Some(l) => t!("request.times_out", after = l).into_owned(),
                        None => t!("request.no_timeout_set").into_owned(),
                    }),
            )
            .content(move |_, _, _| {
                v_flex()
                    .w(px(240.))
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("request.timeout").into_owned()))
                    .child(div().text_xs().text_color(muted).child(t!("request.timeout_hint").into_owned()))
                    .child(Input::new(&input).small().id("timeout-ms"))
            })
            .into_any_element()
    }

    /// Off is the unusual state, so it is the one that gets a label.
    fn render_redirects(&self, cx: &mut Context<Self>) -> AnyElement {
        let follow = self.request.follows_redirects();
        Button::new("follow-redirects")
            .small()
            .icon(Icon::new(Ph::Route))
            .map(|b| if follow { b.ghost() } else { b.outline().label(t!("request.no_redirects").into_owned()) })
            .tooltip(if follow {
                t!("request.redirects_on").into_owned()
            } else {
                t!("request.redirects_off").into_owned()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.request.follow_redirects = Some(!follow);
                this.changed(cx);
            }))
            .into_any_element()
    }

    /// Which HTTP to speak; a click moves to the next choice. Only a forced
    /// version stands out.
    fn render_version(&self, cx: &mut Context<Self>) -> AnyElement {
        let version = self.request.http_version;
        Button::new("http-version")
            .small()
            .map(|b| if version.is_auto() { b.ghost().label("HTTP") } else { b.outline().label(version.label()) })
            .tooltip(match version {
                HttpVersion::Auto => t!("request.version_auto").into_owned(),
                HttpVersion::Http1 => t!("request.version_1").into_owned(),
                HttpVersion::Http2 => t!("request.version_2").into_owned(),
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.request.http_version = version.next();
                this.changed(cx);
            }))
            .into_any_element()
    }

    pub fn set_send_first_choices(&mut self, choices: Vec<(String, String)>) {
        self.send_first = choices;
    }

    /// Send first: a request sent before this one on every send. Only a
    /// chosen one is labelled.
    fn render_send_first(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.request.run_first.clone();
        let chosen = current.as_ref().and_then(|id| self.send_first.iter().find(|(c, _)| c == id));
        let label = chosen.map(|(_, name)| {
            let name = name.rsplit(" / ").next().unwrap_or(name);
            if name.chars().count() > 24 {
                format!("{}…", name.chars().take(23).collect::<String>())
            } else {
                name.to_owned()
            }
        });
        let tooltip = match chosen {
            Some((_, name)) => t!("request.send_first_on", name = name).into_owned(),
            None => t!("request.send_first_hint").into_owned(),
        };
        let current = chosen.map(|(id, _)| id.clone());
        let choices = self.send_first.clone();
        let view = cx.entity().downgrade();
        Button::new("send-first")
            .small()
            .icon(IconName::Network)
            .map(|b| match label {
                Some(label) => b.outline().label(label),
                None => b.ghost(),
            })
            .tooltip(tooltip)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let item = |label: String, id: Option<String>| {
                    let view = view.clone();
                    PopupMenuItem::new(label).checked(current == id).on_click(move |_, _, cx| {
                        let id = id.clone();
                        let _ = view.update(cx, |this, cx| {
                            this.request.run_first = id;
                            this.changed(cx);
                        });
                    })
                };
                let mut menu = menu
                    .scrollable(true)
                    .max_h(px(360.))
                    .label(t!("request.send_first").into_owned())
                    .item(item(t!("request.send_first_none").into_owned(), None));
                for (id, name) in &choices {
                    menu = menu.item(item(name.clone(), Some(id.clone())));
                }
                menu
            })
            .into_any_element()
    }

    /// Like redirects: off is the unusual state, so it is the one labelled.
    fn render_tls(&self, cx: &mut Context<Self>) -> AnyElement {
        let verify = self.request.verifies_tls();
        Button::new("verify-tls")
            .small()
            .map(|b| {
                if verify {
                    b.ghost().icon(Icon::new(Ph::ShieldCheck))
                } else {
                    b.outline().icon(Icon::new(Ph::ShieldSlash)).label(t!("request.no_tls").into_owned())
                }
            })
            .tooltip(if verify { t!("request.tls_on").into_owned() } else { t!("request.tls_off").into_owned() })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.request.verify_tls = if verify { Some(false) } else { None };
                this.changed(cx);
            }))
            .into_any_element()
    }

    fn params_from_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.syncing_query || self.request.protocol != Protocol::Http {
            return;
        }
        let text = self.url.read(cx).value().to_string();
        let current = self.params.read(cx).items(cx);
        let (_, rows) = url_query::split(&text, &current);
        if rows != current {
            self.syncing_query = true;
            self.params.update(cx, |p, cx| p.set_items(&rows, window, cx));
            self.syncing_query = false;
        }
    }

    fn url_from_params(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.syncing_query || self.request.protocol != Protocol::Http {
            return;
        }
        let text = self.url.read(cx).value().to_string();
        let base = url_query::split(&text, &[]).0;
        let shown = url_query::compose(&base, &self.params.read(cx).items(cx));
        if shown != text {
            self.syncing_query = true;
            self.url.update(cx, |u, cx| u.set_value(shown, window, cx));
            self.syncing_query = false;
        }
    }

    /// Adds `code` to the end of the post-response script and turns it on.
    fn add_post_script(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.post_script.read(cx).value().to_string();
        let joined = match current.trim_end() {
            "" => code.to_owned(),
            before => format!("{before}\n\n{code}"),
        };
        self.post_script.update(cx, |s, cx| s.set_value(joined, window, cx));
        self.request.post_response_script.enabled = true;
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let request = self.collect(cx);
        cx.emit(RequestEvent::Changed(Box::new(request)));
        cx.notify();
    }

    fn choose_binary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = crate::files::pick(false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = picked.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update_in(cx, |this, window, cx| this.attach_binary(&path, window, cx));
        })
        .detach();
    }

    fn attach_binary(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        match file::from_path(path) {
            Ok(f) => {
                self.request.body_drafts.binary.file = Some(f);
                self.changed(cx);
            }
            Err(e) => window.push_notification(
                Notification::error(t!("request.attach_failed", path = path.display(), error = e).into_owned()),
                cx,
            ),
        }
    }

    /// Indents the JSON in `editor`, if it is JSON.
    fn format_button(&self, id: &'static str, editor: &Entity<EditorState>, cx: &mut Context<Self>) -> AnyElement {
        let editor = editor.clone();
        let text = editor.read(cx).value();
        let formatted = reqlo_core::json_text::format(&text).filter(|f| *f != text.as_ref());
        Button::new(id)
            .ghost()
            .xsmall()
            .icon(Ph::Sparkle)
            .label(t!("request.format").into_owned())
            .disabled(formatted.is_none())
            .tooltip(t!("request.format_hint").into_owned())
            .on_click(cx.listener(move |_, _, window, cx| {
                let text = editor.read(cx).value();
                if let Some(formatted) = reqlo_core::json_text::format(&text) {
                    editor.update(cx, |s, cx| s.set_value(formatted, window, cx));
                }
            }))
            .into_any_element()
    }

    /// Wraps or unwraps long lines in the body editors.
    fn wrap_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(
            Button::new("wrap-body")
                .ghost()
                .xsmall()
                .icon(Ph::Wrap)
                .label(t!("request.wrap").into_owned())
                .selected(self.wrap)
                .tooltip(if self.wrap {
                    t!("request.no_wrap").into_owned()
                } else {
                    t!("request.wrap_lines").into_owned()
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.wrap = !this.wrap;
                    let wrap = this.wrap;
                    for editor in [&this.body_text, &this.graphql_vars] {
                        editor.update(cx, |s, cx| s.set_soft_wrap(wrap, window, cx));
                    }
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    fn render_binary(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let (drop_bg, drop_edge) = crate::theme::drop_colors(cx);
        let radius = theme.radius;
        // The body takes one file; of several dropped, the first.
        let drop_zone = |el: Stateful<Div>| {
            el.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_bg).border_color(drop_edge)).on_drop(
                cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    if let Some(path) = paths.paths().first() {
                        this.attach_binary(path, window, cx);
                    }
                }),
            )
        };
        let choose = |label: String| {
            Button::new("choose-binary")
                .small()
                .icon(IconName::FolderOpen)
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| this.choose_binary(window, cx)))
        };
        let Some(f) = &self.request.body_drafts.binary.file else {
            return drop_zone(
                v_flex()
                    .id("binary-drop")
                    .items_center()
                    .gap_2()
                    .p_6()
                    .rounded(radius)
                    .border_1()
                    .border_dashed()
                    .border_color(border),
            )
            .child(div().text_sm().text_color(muted).child(t!("request.drop_file").into_owned()))
            .child(choose(t!("request.choose_file").into_owned()))
            .into_any_element();
        };
        let problem = file::problem(f);
        let detail = [
            (f.size > 0).then(|| format_bytes(f.size as usize)),
            (!f.mime_type.is_empty()).then(|| f.mime_type.clone()),
            f.path.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        drop_zone(h_flex().id("binary-file"))
            .gap_3()
            .p_3()
            .rounded(radius)
            .border_1()
            .border_color(if problem.is_some() { danger } else { border })
            .child(
                Icon::new(if problem.is_some() { IconName::TriangleAlert } else { IconName::File })
                    .text_color(if problem.is_some() { danger } else { muted }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(f.name.clone()))
                    .child(div().text_xs().text_color(muted).truncate().child(detail))
                    .when_some(problem, |el, p| el.child(div().text_xs().text_color(danger).child(p))),
            )
            .child(choose(if problem.is_some() {
                t!("request.choose_file").into_owned()
            } else {
                t!("page.replace").into_owned()
            }))
            .child(
                Button::new("remove-binary")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip(t!("request.remove_file").into_owned())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.request.body_drafts.binary.file = None;
                        this.changed(cx);
                    })),
            )
            .into_any_element()
    }

    fn render_inherited(&self, rows: &[Kv], cx: &App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        v_flex().when(!rows.is_empty(), |el| {
            el.mt_3()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(t!("request.inherited").into_owned()))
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

    fn render_extract(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let rules: Vec<ExtractRule> = self
            .extracts
            .read(cx)
            .items(cx)
            .into_iter()
            .map(|kv| ExtractRule { id: kv.id, path: kv.key, variable_name: kv.value, enabled: kv.enabled })
            .collect();
        let preview = self.last.as_ref().and_then(|last| {
            let value = last.json.value()?;
            let rows: Vec<_> = rules.iter().filter(|r| r.enabled && !r.path.trim().is_empty()).collect();
            (!rows.is_empty()).then(|| {
                v_flex()
                    .id("extract-preview")
                    .mt_3()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child(t!("request.from_last").into_owned()))
                    .children(rows.into_iter().map(|r| {
                        let found = check::resolve_path(value, &r.path).map(check::stringify);
                        h_flex()
                            .gap_2()
                            .px_1()
                            .py_0p5()
                            .border_t_1()
                            .border_color(border)
                            .text_sm()
                            .child(div().w(px(22.)))
                            .child(div().flex_1().truncate().text_color(muted).child(r.path.clone()))
                            .child(match found {
                                Some(v) => {
                                    div().flex_1().truncate().font_family(theme.mono_font_family.clone()).child(v)
                                }
                                None => div().flex_1().text_color(danger).child(t!("request.not_found").into_owned()),
                            })
                            .child(div().w(px(28.)))
                    }))
            })
        });
        v_flex()
            .child(self.extracts.clone())
            .children(preview)
            .child(div().mt_3().text_xs().text_color(muted).child(
                "After each send, these values from the JSON response are saved as variables in the active \
                 environment, so the next request can use {{TOKEN}}.",
            ))
            .into_any_element()
    }

    fn script_config(&self, phase: Phase) -> &ScriptConfig {
        match phase {
            Phase::Pre => &self.request.pre_request_script,
            Phase::Post => &self.request.post_response_script,
        }
    }

    fn render_script(&self, phase: Phase, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, warning, border) = (theme.muted_foreground, theme.danger, theme.warning, theme.border);
        let mono = theme.mono_font_family.clone();
        let (title, editor) = match phase {
            Phase::Pre => ("Pre-request", &self.pre_script),
            Phase::Post => ("Post-response", &self.post_script),
        };
        let enabled = self.script_config(phase).enabled;
        let output = self.script_runs[phase as usize].as_ref().map(|run| {
            let tests = (phase == Phase::Post && !run.tests.is_empty()).then(|| {
                let passed = run.tests.iter().filter(|t| t.passed).count();
                div().text_xs().text_color(muted).child(format!("{passed}/{} tests passed", run.tests.len()))
            });
            v_flex()
                .id(("script-output", phase as usize))
                .gap_0p5()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(border)
                .text_xs()
                .font_family(mono.clone())
                .children(run.logs.iter().map(|log| {
                    let color = match log.level {
                        LogLevel::Error => danger,
                        LogLevel::Warn => warning,
                        LogLevel::Log | LogLevel::Info => theme.foreground,
                    };
                    div().text_color(color).child(log.text.clone())
                }))
                .children(
                    run.error
                        .as_ref()
                        .map(|e| div().text_color(danger).child(t!("request.error", error = e).into_owned())),
                )
                .children(tests)
                .when(run.logs.is_empty() && run.error.is_none() && run.tests.is_empty(), |el| {
                    el.child(div().text_color(muted).child(t!("request.no_output").into_owned()))
                })
        });
        let examples = (phase == Phase::Post).then(|| {
            let view = cx.entity().downgrade();
            Button::new("visual-examples")
                .xsmall()
                .ghost()
                .icon(Icon::new(crate::assets::Ph::ChartLine))
                .label(t!("request.visual_examples").into_owned())
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    for (key, code) in VISUAL_EXAMPLES {
                        let view = view.clone();
                        menu = menu.item(PopupMenuItem::new(t!(*key).into_owned()).on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.add_post_script(code, window, cx));
                        }));
                    }
                    menu
                })
        });
        v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(Checkbox::new(("script-on", phase as usize)).checked(enabled).label(title).on_click(
                        cx.listener(move |this, checked: &bool, _, cx| {
                            match phase {
                                Phase::Pre => this.request.pre_request_script.enabled = *checked,
                                Phase::Post => this.request.post_response_script.enabled = *checked,
                            }
                            this.changed(cx);
                        }),
                    ))
                    .children(examples),
            )
            .child(div().h(px(120.)).opacity(if enabled { 1. } else { 0.6 }).child(Editor::new(editor).h_full()))
            .children(output)
    }

    fn render_scripts(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_4()
            .child(self.render_script(Phase::Pre, cx))
            .child(self.render_script(Phase::Post, cx))
            .child(div().text_xs().text_color(muted).child(
                "Scripts run in a sandbox with no network or file access, for up to 2 seconds. Variables set on \
                 `environment` are saved to the active environment; console.log output shows here.",
            ))
            .into_any_element()
    }

    /// The post-response script's tests, under the assertion rules.
    fn render_script_tests(&self, cx: &App) -> Option<impl IntoElement> {
        let run = self.script_runs[Phase::Post as usize].as_ref()?;
        if run.tests.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (muted, danger, success, border) = (theme.muted_foreground, theme.danger, theme.success, theme.border);
        Some(
            v_flex()
                .mt_4()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(t!("request.from_script").into_owned()))
                .children(run.tests.iter().map(|t| {
                    h_flex()
                        .gap_2()
                        .px_1()
                        .py_0p5()
                        .border_t_1()
                        .border_color(border)
                        .text_sm()
                        .child(
                            div().w(px(16.)).text_color(if t.passed { success } else { danger }).child(if t.passed {
                                "✓"
                            } else {
                                "✗"
                            }),
                        )
                        .child(div().flex_1().truncate().child(t.name.clone()))
                        .when(!t.passed, |el| {
                            el.child(div().flex_1().truncate().text_color(danger).child(t.message.clone()))
                        })
                })),
        )
    }

    fn render_mock(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, radius) = (theme.muted_foreground, theme.border, theme.radius);
        let enabled = self.request.mock.enabled;
        let field = |label: String, input: &Entity<InputState>, width: f32| {
            v_flex()
                .gap_1()
                .w(px(width))
                .child(div().text_xs().text_color(muted).child(label))
                .child(Input::new(input).small())
        };
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex()
                    .gap_4()
                    .justify_between()
                    .items_start()
                    .p_3()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t!("request.mock_this").into_owned()),
                            )
                            .child(div().text_xs().text_color(muted).child(
                                "Send answers with the response below instead of calling the network, so the \
                                 Extract and Tests rules and the post-response script can be tried offline. Only \
                                 Send inside Reqlo sees it; nothing is served to other apps.",
                            )),
                    )
                    .child(
                        Checkbox::new("mock-on")
                            .flex_none()
                            .checked(enabled)
                            .label(if enabled { "On" } else { "Off" })
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.request.mock.enabled = *checked;
                                this.changed(cx);
                            })),
                    ),
            )
            .child(self.render_examples(cx))
            .child(
                h_flex()
                    .gap_3()
                    .when(self.request.mock.active_example().is_some(), |el| {
                        el.child(field(t!("request.example").into_owned(), &self.mock_name, 180.))
                    })
                    .child(field("Status".into(), &self.mock_status, 100.))
                    .child(div().flex_1().child(field("Content-Type".into(), &self.mock_content_type, 360.)))
                    .child(field(t!("request.delay").into_owned(), &self.mock_delay, 120.)),
            )
            .child(div().text_xs().text_color(muted).child("Body"))
            .child(div().flex_1().min_h(px(160.)).child(Editor::new(&self.mock_body).h_full()))
            .into_any_element()
    }

    /// The saved responses the mock can be: pick one to make it the mock.
    fn render_examples(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mock = &self.request.mock;
        let chips = mock.examples.iter().enumerate().map(|(ix, e)| {
            let id = e.id.clone();
            let active = e.id == mock.active;
            let name = if e.name.trim().is_empty() { reqlo_core::status_name(e.status) } else { e.name.clone() };
            Button::new(("mock-example", ix))
                .xsmall()
                .map(|b| if active { b.primary() } else { b.outline() })
                .label(name)
                .tooltip(if active {
                    t!("request.mock_active").into_owned()
                } else {
                    t!("request.mock_use").into_owned()
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.collect(cx);
                    this.request.mock.select(&id);
                    this.load_mock(window, cx);
                    this.changed(cx);
                }))
        });
        let remove = mock.active_example().map(|e| {
            let id = e.id.clone();
            Button::new("remove-mock-example")
                .xsmall()
                .ghost()
                .icon(IconName::Delete)
                .tooltip(t!("request.delete_example").into_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.collect(cx);
                    this.request.mock.remove_example(&id);
                    this.load_mock(window, cx);
                    this.changed(cx);
                }))
        });
        h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .child(div().text_xs().text_color(muted).child(t!("request.examples").into_owned()))
            .when(mock.examples.is_empty(), |el| {
                el.child(div().text_xs().text_color(muted).child(t!("request.no_examples").into_owned()))
            })
            .children(chips)
            .child(
                Button::new("add-mock-example")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Plus)
                    .label(if mock.active_example().is_some() {
                        t!("request.new_example").into_owned()
                    } else {
                        t!("request.keep_example").into_owned()
                    })
                    .tooltip(if mock.active_example().is_some() {
                        t!("request.new_example_hint").into_owned()
                    } else {
                        t!("request.keep_example_hint").into_owned()
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.collect(cx);
                        let mock = &mut this.request.mock;
                        if mock.active_example().is_some() {
                            mock.add_example(200, mock.content_type.clone(), String::new());
                        } else {
                            mock.keep_as_example();
                        }
                        this.load_mock(window, cx);
                        this.changed(cx);
                    })),
            )
            .children(remove)
            .into_any_element()
    }

    fn render_message(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let heading = |title: String, detail: String| {
            v_flex()
                .gap_0p5()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_xs().text_color(muted).child(detail))
        };
        let socket_io = self.request.websocket.socket_io.enabled;
        let mqtt = self.request.websocket.mqtt.enabled;
        let mqtt_fields = mqtt.then(|| self.render_mqtt(cx));
        let sio_fields = socket_io.then(|| {
            v_flex()
                .gap_3()
                .child(heading(t!("sio.title").into_owned(), t!("sio.detail").into_owned()))
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child(t!("sio.path").into_owned()))
                        .child(Input::new(&self.sio_path).small()),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child(t!("sio.auth").into_owned()))
                        .child(Input::new(&self.sio_auth).small()),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child(t!("sio.listen").into_owned()))
                        .child(Input::new(&self.sio_listen).small()),
                )
        });
        v_flex()
            .gap_4()
            .children(sio_fields)
            .children(mqtt_fields)
            .when(!socket_io && !mqtt, |el| {
                el.child(
                    v_flex()
                        .gap_2()
                        .child(heading(
                            "Subprotocols".into(),
                            "Offered as Sec-WebSocket-Protocol during the handshake; the server picks one. \
                         Comma-separated."
                                .into(),
                        ))
                        .child(Input::new(&self.subprotocols).small()),
                )
            })
            .child(
                v_flex()
                    .gap_2()
                    .child(heading(
                        "Saved messages".into(),
                        if mqtt {
                            t!("mqtt.saved").into_owned()
                        } else if socket_io {
                            t!("sio.saved").into_owned()
                        } else {
                            "Messages you send often, like a subscribe frame or a ping. Once connected they appear \
                             as buttons above the composer. Saved with the request; the message log is not."
                                .into()
                        },
                    ))
                    .child(self.ws_drafts.clone()),
            )
            .when(!mqtt, |el| {
                el.child(div().text_xs().text_color(muted).child(
                    "Unlike a browser, Reqlo sends the Headers and Auth tabs on the handshake, so a server that \
                     wants a token in a header gets one.",
                ))
            })
            .into_any_element()
    }

    /// The broker connection's settings: client id, topics, QoS, retain.
    fn render_mqtt(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let m = &self.request.websocket.mqtt;
        let field = |label: String, input: &Entity<InputState>| {
            v_flex().gap_1().child(div().text_xs().text_color(muted).child(label)).child(Input::new(input).small())
        };
        let qos = h_flex().gap_1().children((0u8..=2).map(|q| {
            Button::new(("mqtt-qos", q as usize)).small().outline().label(q.to_string()).selected(m.qos == q).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.request.websocket.mqtt.qos = q;
                    this.changed(cx);
                }),
            )
        }));
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_0p5()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(t!("mqtt.title").into_owned()))
                    .child(div().text_xs().text_color(muted).child(t!("mqtt.detail").into_owned())),
            )
            .child(field(t!("mqtt.client_id").into_owned(), &self.mqtt_client_id))
            .child(field(t!("mqtt.topics").into_owned(), &self.mqtt_topics))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child(t!("mqtt.qos").into_owned()))
                    .child(qos)
                    .child(div().text_xs().text_color(muted).child(t!("mqtt.qos_hint").into_owned())),
            )
            .child(Checkbox::new("mqtt-retain").checked(m.retain).label(t!("mqtt.retain").into_owned()).on_click(
                cx.listener(|this, checked: &bool, _, cx| {
                    this.request.websocket.mqtt.retain = *checked;
                    this.changed(cx);
                }),
            ))
            .into_any_element()
    }

    fn render_grpc(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let protos = &self.request.grpc.protos;
        let files = if protos.is_empty() {
            t!("grpc.no_proto").into_owned()
        } else {
            protos.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
        };
        let streaming = self.grpc_methods.as_ref().ok().and_then(|m| {
            m.iter().find(|m| m.path == self.request.grpc.method).filter(|m| m.client_streaming || m.server_streaming)
        });
        let status = match (&self.grpc_methods, streaming) {
            (Err(e), _) => Some((danger, e.clone())),
            (Ok(m), _) if m.is_empty() && !protos.is_empty() => Some((muted, t!("grpc.no_methods").into_owned())),
            (Ok(_), Some(_)) => Some((muted, t!("grpc.stream_note").into_owned())),
            _ => None,
        };
        let sample = Button::new("grpc-sample")
            .ghost()
            .xsmall()
            .icon(Ph::Sparkle)
            .label(t!("grpc.sample").into_owned())
            .tooltip(t!("grpc.sample_hint").into_owned())
            .disabled(self.request.grpc.method.is_empty())
            .on_click(cx.listener(|this, _, window, cx| {
                this.fill_grpc_sample(true, window, cx);
            }));
        let check = json_check(&self.grpc_message, "Valid JSON", "Invalid JSON", cx);
        let format = self.format_button("format-grpc", &self.grpc_message, cx);
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("choose-proto")
                            .small()
                            .outline()
                            .icon(IconName::File)
                            .label(t!("grpc.choose").into_owned())
                            .tooltip(t!("grpc.choose_hint").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.choose_protos(window, cx))),
                    )
                    .child(div().flex_1().min_w_0().text_xs().text_color(muted).truncate().child(files))
                    .child(
                        div().w(px(320.)).child(
                            Select::new(&self.grpc_method)
                                .small()
                                .placeholder(t!("grpc.method").into_owned())
                                .id("grpc-method"),
                        ),
                    ),
            )
            .children(status.map(|(color, text)| div().text_xs().text_color(color).child(text)))
            .child(
                code_pane(
                    "JSON",
                    Some(check),
                    Some(h_flex().gap_1().child(sample).child(format).into_any_element()),
                    self.wrap_button(cx),
                    &self.grpc_message,
                    cx,
                )
                .flex_1(),
            )
            .into_any_element()
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().py_2().text_sm().text_color(muted).child(text).into_any_element();
        let body = match self.request.body_type {
            BodyType::None => note(t!("request.no_body").into_owned()),
            BodyType::Json | BodyType::Xml | BodyType::Raw => {
                let (lang, check) = match self.request.body_type {
                    BodyType::Json => ("JSON", Some(json_check(&self.body_text, "Valid JSON", "Invalid JSON", cx))),
                    BodyType::Xml => ("XML", None),
                    _ => ("Text", None),
                };
                let format = (self.request.body_type == BodyType::Json)
                    .then(|| self.format_button("format-body", &self.body_text, cx));
                code_pane(lang, check, format, self.wrap_button(cx), &self.body_text, cx).size_full().into_any_element()
            }
            BodyType::Graphql => {
                let clean = Button::new("clean-query")
                    .ghost()
                    .xsmall()
                    .icon(Ph::Broom)
                    .label(t!("request.clean").into_owned())
                    .tooltip(t!("request.clean_hint").into_owned())
                    .on_click(cx.listener(|this, _, window, cx| {
                        let text = this.body_text.read(cx).value().to_string();
                        if text.trim() != text {
                            let text = text.trim().to_owned();
                            this.body_text.update(cx, |s, cx| s.set_value(text, window, cx));
                        }
                    }));
                let check = json_check(&self.graphql_vars, "Variables ready", "Variables JSON invalid", cx);
                let check = (check.0 != Tone::Success).then_some(check);
                h_flex()
                    .size_full()
                    .gap_3()
                    .items_start()
                    .child(
                        code_pane(
                            "GraphQL",
                            None,
                            Some(h_flex().gap_1().child(self.schema_button(cx)).child(clean).into_any_element()),
                            self.wrap_button(cx),
                            &self.body_text,
                            cx,
                        )
                        .flex_1()
                        .h_full(),
                    )
                    .child(
                        v_flex().w(px(320.)).h_full().gap_2().child(Input::new(&self.operation_name).small()).child(
                            code_pane(
                                "Variables",
                                check,
                                Some(self.format_button("format-vars", &self.graphql_vars, cx)),
                                None,
                                &self.graphql_vars,
                                cx,
                            )
                            .flex_1(),
                        ),
                    )
                    .into_any_element()
            }
            BodyType::UrlEncoded => self.url_encoded.clone().into_any_element(),
            BodyType::FormData => self.form_data.clone().into_any_element(),
            BodyType::Binary => self.render_binary(cx),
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
        let tabs = self.tabs();
        if !tabs.contains(&self.tab) {
            self.tab = tabs[0];
        }
        let selected = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        let is_ws = self.is_ws();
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
            TabKind::Extract => self.render_extract(cx),
            TabKind::Scripts => self.render_scripts(cx),
            TabKind::Tests => {
                v_flex().child(self.assertions.clone()).children(self.render_script_tests(cx)).into_any_element()
            }
            TabKind::Mock => self.render_mock(cx),
            TabKind::Message => self.render_message(cx),
            TabKind::Grpc => self.render_grpc(cx),
            TabKind::Docs => self.docs.clone().into_any_element(),
        };
        let extract_n = check::active_extracts(&self.request.extracts).count();
        let mut results: Vec<bool> =
            self.assertions.read(cx).outcomes(cx).unwrap_or_default().iter().map(|o| o.passed).collect();
        if let Some(run) = &self.script_runs[Phase::Post as usize] {
            results.extend(run.tests.iter().map(|t| t.passed));
        }
        let tests_label = if results.is_empty() {
            format!("Tests{}", count(self.assertions.read(cx).enabled_count()))
        } else {
            format!("Tests {}/{}", results.iter().filter(|p| **p).count(), results.len())
        };
        let scripts_on = [&self.request.pre_request_script, &self.request.post_response_script]
            .iter()
            .filter(|s| s.enabled && !s.source.trim().is_empty())
            .count();
        let is_grpc = self.is_grpc();
        let net_controls = if is_ws {
            None
        } else {
            let redirects =
                (!is_grpc).then(|| [self.render_send_first(cx), self.render_redirects(cx), self.render_version(cx)]);
            Some((self.render_timeout(cx), redirects, self.render_tls(cx)))
        };
        let theme = cx.theme();

        let collapsed = self.collapsed;
        v_flex()
            .when(!collapsed, |el| el.size_full())
            .child(h_flex().px_3().pt_3().pb_1().child(Input::new(&self.name).appearance(false).small()))
            .child(
                h_flex()
                    .px_3()
                    .gap_2()
                    .child(
                        div()
                            .w(px(110.))
                            .text_color(request_badge(&self.request, cx).1)
                            .child(Select::new(&self.method).small().id("method")),
                    )
                    .child(
                        VarSuggest::wrap(
                            &self.url_suggest,
                            Input::new(&self.url).small().id("url").on_paste({
                                let this = cx.entity().downgrade();
                                move |item, _, cx| {
                                    // A plain URL pastes as text, as usual.
                                    let Some(text) = item.text().filter(|t| reqlo_core::curl::looks_like_curl(t))
                                    else {
                                        return false;
                                    };
                                    if reqlo_core::curl::parse(&text).url.is_empty() {
                                        return false;
                                    }
                                    this.update(cx, |_, cx| cx.emit(RequestEvent::PasteCurl(text))).is_ok()
                                }
                            }),
                            cx,
                        )
                        .flex_1(),
                    )
                    .when_some(net_controls, |el, (timeout, redirects, tls)| {
                        el.child(timeout).children(redirects.into_iter().flatten()).child(tls)
                    })
                    .when(!is_ws && !is_grpc, |el| {
                        el.child(
                            Button::new("show-code")
                                .small()
                                .ghost()
                                .label(t!("request.code").into_owned())
                                .tooltip(t!("request.code_hint").into_owned())
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEvent::ShowCode))),
                        )
                    })
                    .child(if is_ws {
                        let (id, label, primary) = match self.ws_status {
                            WsStatus::Connecting => ("ws-cancel", "Cancel", false),
                            WsStatus::Open | WsStatus::Closing => ("disconnect", "Disconnect", false),
                            WsStatus::Idle | WsStatus::Closed => ("connect", "Connect", true),
                        };
                        Button::new(id)
                            .small()
                            .label(label)
                            .when(primary, |b| b.primary())
                            .disabled(self.ws_status == WsStatus::Closing)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEvent::Send)))
                    } else if self.sending {
                        Button::new("cancel")
                            .small()
                            .label(t!("common.cancel").into_owned())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEvent::Cancel)))
                    } else {
                        Button::new("send")
                            .primary()
                            .small()
                            .label(t!("request.send").into_owned())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEvent::Send)))
                    }),
            )
            .child(
                h_flex()
                    .px_3()
                    .pt_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            TabBar::new("request-tabs")
                                .small()
                                .selected_index(selected)
                                .children(tabs.iter().map(|tab| {
                                    Tab::new().label(match tab {
                                        TabKind::Params => format!("Params{}", count(params_n)),
                                        TabKind::Headers if is_grpc => format!("Metadata{}", count(headers_n)),
                                        TabKind::Headers => format!("Headers{}", count(headers_n)),
                                        TabKind::Grpc => "Message".into(),
                                        TabKind::Body => "Body".into(),
                                        TabKind::Auth => "Auth".into(),
                                        TabKind::Extract => format!("Extract{}", count(extract_n)),
                                        TabKind::Scripts => format!("Scripts{}", count(scripts_on)),
                                        TabKind::Tests => tests_label.clone(),
                                        TabKind::Mock if self.request.mock.enabled => "Mock · On".into(),
                                        TabKind::Mock => "Mock".into(),
                                        TabKind::Docs if !self.request.docs.trim().is_empty() => "Docs ·".into(),
                                        TabKind::Docs => "Docs".into(),
                                        TabKind::Message => {
                                            format!("Message{}", count(self.request.websocket.message_drafts.len()))
                                        }
                                    })
                                }))
                                .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                    if let Some(tab) = this.tabs().get(*ix) {
                                        this.tab = *tab;
                                    }
                                    if this.collapsed {
                                        cx.emit(RequestEvent::Collapse(false));
                                    }
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        Button::new("collapse-request")
                            .ghost()
                            .xsmall()
                            .icon(if collapsed { IconName::ChevronDown } else { IconName::ChevronUp })
                            .tooltip(if collapsed {
                                t!("request.show_panel").into_owned()
                            } else {
                                t!("request.hide_panel").into_owned()
                            })
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(RequestEvent::Collapse(!collapsed)))),
                    ),
            )
            .when(!collapsed, |el| {
                el.child(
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
            })
    }
}
