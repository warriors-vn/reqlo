//! Auth settings, for a request or for a collection's / folder's defaults.

use gpui_kit::component::{
    ActiveTheme as _, IndexPath, Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::{ApiKeyLocation, Auth, AuthType};

type Choice = SelectState<SearchableVec<SharedString>>;

pub struct AuthEditor {
    /// Requests can inherit; a collection's own auth can't.
    allow_inherit: bool,
    auth: Auth,
    kind: Entity<Choice>,
    add_to: Entity<Choice>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    token: Entity<InputState>,
    key: Entity<InputState>,
    value: Entity<InputState>,
    /// Where an inherited auth comes from, shown under "Inherit".
    inherited_from: Option<String>,
    _subscriptions: Vec<Subscription>,
}

pub enum AuthEvent {
    Changed,
}

impl EventEmitter<AuthEvent> for AuthEditor {}

fn kinds(allow_inherit: bool) -> Vec<AuthType> {
    AuthType::ALL
        .into_iter()
        .filter(|k| allow_inherit || *k != AuthType::Inherit)
        .filter(|k| *k != AuthType::Oauth2) // shown read-only below until the flow is ported
        .collect()
}

const LOCATIONS: [ApiKeyLocation; 2] = [ApiKeyLocation::Header, ApiKeyLocation::Query];

impl AuthEditor {
    pub fn new(allow_inherit: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let labels: Vec<SharedString> = kinds(allow_inherit).iter().map(|k| k.label().into()).collect();
        let kind = cx.new(|cx| SelectState::new(SearchableVec::new(labels), Some(IndexPath::new(0)), window, cx));
        let add_to = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(vec![SharedString::from("Header"), SharedString::from("Query param")]),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let input = |placeholder: &'static str, masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(masked))
        };
        let username = input("Username", false, window, cx);
        let password = input("Password", true, window, cx);
        let token = input("Token, e.g. {{token}}", true, window, cx);
        let key = input("Name, e.g. X-API-Key", false, window, cx);
        let value = input("Value", true, window, cx);

        let mut subs = vec![
            cx.subscribe_in(&kind, window, |this, _, event: &SelectEvent<SearchableVec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
                if let Some(k) = kinds(this.allow_inherit).into_iter().find(|k| k.label() == label.as_ref()) {
                    this.auth.kind = k;
                    cx.emit(AuthEvent::Changed);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&add_to, window, |this, _, event: &SelectEvent<SearchableVec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
                this.auth.add_to =
                    Some(if label.as_ref() == "Header" { ApiKeyLocation::Header } else { ApiKeyLocation::Query });
                cx.emit(AuthEvent::Changed);
            }),
        ];
        for field in [&username, &password, &token, &key, &value] {
            subs.push(cx.subscribe_in(field, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.read_fields(cx);
                    cx.emit(AuthEvent::Changed);
                }
            }));
        }
        Self {
            allow_inherit,
            auth: Auth::of(if allow_inherit { AuthType::Inherit } else { AuthType::None }),
            kind,
            add_to,
            username,
            password,
            token,
            key,
            value,
            inherited_from: None,
            _subscriptions: subs,
        }
    }

    pub fn set_auth(
        &mut self,
        auth: &Auth,
        inherited_from: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.auth = auth.clone();
        self.inherited_from = inherited_from;
        let ix = kinds(self.allow_inherit).iter().position(|k| *k == auth.kind);
        self.kind.update(cx, |s, cx| s.set_selected_index(ix.map(IndexPath::new), window, cx));
        let loc = LOCATIONS.iter().position(|l| Some(*l) == auth.add_to).unwrap_or(0);
        self.add_to.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(loc)), window, cx));
        for (input, text) in [
            (&self.username, &auth.username),
            (&self.password, &auth.password),
            (&self.token, &auth.token),
            (&self.key, &auth.key),
            (&self.value, &auth.value),
        ] {
            let text = text.clone().unwrap_or_default();
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn read_fields(&mut self, cx: &App) {
        let get = |input: &Entity<InputState>| {
            let v = input.read(cx).value().to_string();
            (!v.is_empty()).then_some(v)
        };
        self.auth.username = get(&self.username);
        self.auth.password = get(&self.password);
        self.auth.token = get(&self.token);
        self.auth.key = get(&self.key);
        self.auth.value = get(&self.value);
    }

    pub fn auth(&self) -> Auth {
        self.auth.clone()
    }
}

fn field(label: &'static str, input: &Entity<InputState>, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(label))
        .child(Input::new(input).small().mask_toggle())
}

impl Render for AuthEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_sm().text_color(muted).child(text);
        v_flex()
            .gap_3()
            .max_w(px(520.))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child("Type"))
                    .child(Select::new(&self.kind).small().w(px(200.)).id("auth-type")),
            )
            .child(match self.auth.kind {
                AuthType::Inherit => note(match &self.inherited_from {
                    Some(from) => format!("Uses the auth configured on “{from}”."),
                    None => "Nothing above this request configures auth, so none is sent.".into(),
                })
                .into_any_element(),
                AuthType::None => note("No Authorization header is sent.".into()).into_any_element(),
                AuthType::Basic => v_flex()
                    .gap_2()
                    .child(field("Username", &self.username, cx))
                    .child(field("Password", &self.password, cx))
                    .into_any_element(),
                AuthType::Bearer => field("Token", &self.token, cx).into_any_element(),
                AuthType::ApiKey => v_flex()
                    .gap_2()
                    .child(field("Key", &self.key, cx))
                    .child(field("Value", &self.value, cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().text_sm().child("Add to"))
                            .child(Select::new(&self.add_to).small().w(px(160.)).id("auth-add-to")),
                    )
                    .into_any_element(),
                AuthType::Oauth2 => {
                    note("OAuth 2.0 is configured in the web version for now. A cached token is still sent.".into())
                        .into_any_element()
                }
            })
    }
}
