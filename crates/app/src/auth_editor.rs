//! Auth settings, for a request or for a collection's / folder's defaults.

use gpui_kit::component::{
    ActiveTheme as _, IconName, IndexPath, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::{ApiKeyLocation, Auth, AuthType, OAuth2CachedToken, OAuth2Config, OAuth2GrantType};
use reqlo_core::oauth2::{self, TokenState};
use rust_i18n::t;

use crate::var_suggest::VarSuggest;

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
    grant: Entity<Choice>,
    auth_url: Entity<InputState>,
    token_url: Entity<InputState>,
    client_id: Entity<InputState>,
    client_secret: Entity<InputState>,
    scope: Entity<InputState>,
    aws_access: Entity<InputState>,
    aws_secret: Entity<InputState>,
    aws_region: Entity<InputState>,
    aws_service: Entity<InputState>,
    aws_session: Entity<InputState>,
    /// The selected environment, which a cached token should match.
    environment_id: Option<String>,
    token_busy: Option<TokenBusy>,
    /// Where an inherited auth comes from, shown under "Inherit".
    inherited_from: Option<String>,
    /// `{{variable}}` completion for each text field.
    suggest: Vec<Entity<VarSuggest>>,
    _subscriptions: Vec<Subscription>,
}

pub enum AuthEvent {
    Changed,
    /// Get New Access Token was pressed.
    GetToken,
    CancelToken,
}

/// What a token fetch is waiting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenBusy {
    Fetching,
    SigningIn,
}

const GRANTS: [(OAuth2GrantType, &str); 2] = [
    (OAuth2GrantType::ClientCredentials, "Client credentials"),
    (OAuth2GrantType::AuthorizationCode, "Authorization code"),
];

impl EventEmitter<AuthEvent> for AuthEditor {}

fn kinds(allow_inherit: bool) -> Vec<AuthType> {
    AuthType::ALL.into_iter().filter(|k| allow_inherit || *k != AuthType::Inherit).collect()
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
        let input = |placeholder: String, masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(masked))
        };
        let username = input(t!("auth.username").into_owned(), false, window, cx);
        let password = input(t!("auth.password").into_owned(), true, window, cx);
        let token = input("Token, e.g. {{token}}".into(), true, window, cx);
        let key = input("Name, e.g. X-API-Key".into(), false, window, cx);
        let value = input("Value".into(), true, window, cx);
        let grant = cx.new(|cx| {
            let labels: Vec<SharedString> = GRANTS.iter().map(|(_, l)| SharedString::from(*l)).collect();
            SelectState::new(SearchableVec::new(labels), Some(IndexPath::new(0)), window, cx)
        });
        let auth_url = input("https://id.example.com/oauth/authorize".into(), false, window, cx);
        let token_url = input("https://id.example.com/oauth/token".into(), false, window, cx);
        let client_id = input("{{clientId}}".into(), false, window, cx);
        let client_secret = input("{{clientSecret}}".into(), true, window, cx);
        let scope = input("read write".into(), false, window, cx);
        let aws_access = input("{{awsAccessKey}}".into(), false, window, cx);
        let aws_secret = input("{{awsSecretKey}}".into(), true, window, cx);
        let aws_region = input("us-east-1".into(), false, window, cx);
        let aws_service = input("s3, execute-api, dynamodb…".into(), false, window, cx);
        let aws_session = input(t!("auth.session_hint").into_owned(), true, window, cx);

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
            cx.subscribe_in(&grant, window, |this, _, event: &SelectEvent<SearchableVec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
                if let Some((g, _)) = GRANTS.iter().find(|(_, l)| *l == label.as_ref()) {
                    this.auth.oauth2.get_or_insert_default().grant_type = *g;
                    cx.emit(AuthEvent::Changed);
                    cx.notify();
                }
            }),
        ];
        let fields = [
            &username,
            &password,
            &token,
            &key,
            &value,
            &auth_url,
            &token_url,
            &client_id,
            &client_secret,
            &scope,
            &aws_access,
            &aws_secret,
            &aws_region,
            &aws_service,
            &aws_session,
        ];
        for field in fields {
            subs.push(cx.subscribe_in(field, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.read_fields(cx);
                    cx.emit(AuthEvent::Changed);
                }
            }));
        }
        let suggest = fields.into_iter().map(|input| VarSuggest::attach(input, cx)).collect();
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
            grant,
            auth_url,
            token_url,
            client_id,
            client_secret,
            scope,
            aws_access,
            aws_secret,
            aws_region,
            aws_service,
            aws_session,
            environment_id: None,
            token_busy: None,
            inherited_from: None,
            suggest,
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
        let o = auth.oauth2.clone().unwrap_or_default();
        let g = GRANTS.iter().position(|(g, _)| *g == o.grant_type).unwrap_or(0);
        self.grant.update(cx, |s, cx| s.set_selected_index(Some(IndexPath::new(g)), window, cx));
        for (input, text) in [
            (&self.auth_url, o.auth_url.unwrap_or_default()),
            (&self.token_url, o.token_url),
            (&self.client_id, o.client_id),
            (&self.client_secret, o.client_secret.unwrap_or_default()),
            (&self.scope, o.scope.unwrap_or_default()),
        ] {
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
        let a = auth.aws.clone().unwrap_or_default();
        for (input, text) in [
            (&self.aws_access, a.access_key),
            (&self.aws_secret, a.secret_key),
            (&self.aws_region, a.region),
            (&self.aws_service, a.service),
            (&self.aws_session, a.session_token.unwrap_or_default()),
        ] {
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
        cx.notify();
    }

    pub fn set_environment(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.environment_id = id;
        cx.notify();
    }

    pub fn set_token_busy(&mut self, busy: Option<TokenBusy>, cx: &mut Context<Self>) {
        self.token_busy = busy;
        cx.notify();
    }

    /// Stores a fetched token (or forgets it), as an edit the owner saves.
    pub fn set_token(&mut self, token: Option<OAuth2CachedToken>, cx: &mut Context<Self>) {
        self.auth.oauth2.get_or_insert_default().cached_token = token;
        cx.emit(AuthEvent::Changed);
        cx.notify();
    }

    pub fn oauth2(&self) -> OAuth2Config {
        self.auth.oauth2.clone().unwrap_or_default()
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
        let o = self.auth.oauth2.get_or_insert_default();
        o.auth_url = get(&self.auth_url);
        o.token_url = self.token_url.read(cx).value().to_string();
        o.client_id = self.client_id.read(cx).value().to_string();
        o.client_secret = get(&self.client_secret);
        o.scope = get(&self.scope);
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        self.auth.aws = Some(reqlo_core::model::AwsSigV4 {
            access_key: text(&self.aws_access),
            secret_key: text(&self.aws_secret),
            region: text(&self.aws_region),
            service: text(&self.aws_service),
            session_token: get(&self.aws_session),
        })
        .filter(|a| *a != reqlo_core::model::AwsSigV4::default());
    }

    pub fn auth(&self) -> Auth {
        self.auth.clone()
    }
}

impl AuthEditor {
    /// A labelled input that completes `{{variables}}`; `masked` ones get a
    /// show/hide toggle.
    fn field(&self, label: impl Into<SharedString>, input: &Entity<InputState>, masked: bool, cx: &App) -> Div {
        let field = Input::new(input).small().when(masked, |i| i.mask_toggle());
        let suggest = self.suggest.iter().find(|s| s.read(cx).input() == input);
        v_flex().gap_1().child(div().text_xs().text_color(cx.theme().muted_foreground).child(label.into())).child(
            match suggest {
                Some(suggest) => VarSuggest::wrap(suggest, field, cx),
                None => div().child(field),
            },
        )
    }
}

impl Render for AuthEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_sm().text_color(muted).child(text);
        let wide = self.auth.kind == AuthType::Oauth2;
        v_flex()
            .gap_3()
            .max_w(px(if wide { 760. } else { 520. }))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child(t!("auth.type").into_owned()))
                    .child(div().w(px(200.)).child(Select::new(&self.kind).small().id("auth-type"))),
            )
            .child(match self.auth.kind {
                AuthType::Inherit => note(match &self.inherited_from {
                    Some(from) => format!("Uses the auth configured on “{from}”."),
                    None => t!("auth.inherit_none").into_owned(),
                })
                .into_any_element(),
                AuthType::None => note(t!("auth.none").into_owned()).into_any_element(),
                AuthType::Basic | AuthType::Digest => v_flex()
                    .gap_2()
                    .child(self.field(t!("auth.username").into_owned(), &self.username, false, cx))
                    .child(self.field(t!("auth.password").into_owned(), &self.password, true, cx))
                    .into_any_element(),
                AuthType::Bearer => self.field("Token", &self.token, true, cx).into_any_element(),
                AuthType::AwsSigV4 => v_flex()
                    .gap_2()
                    .child(self.field(t!("auth.access_key").into_owned(), &self.aws_access, false, cx))
                    .child(self.field(t!("auth.secret_key").into_owned(), &self.aws_secret, true, cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(self.field("Region", &self.aws_region, false, cx)))
                            .child(div().flex_1().child(self.field("Service", &self.aws_service, false, cx))),
                    )
                    .child(self.field(t!("auth.session_token").into_owned(), &self.aws_session, true, cx))
                    .into_any_element(),
                AuthType::ApiKey => v_flex()
                    .gap_2()
                    .child(self.field("Key", &self.key, false, cx))
                    .child(self.field("Value", &self.value, true, cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().text_sm().child(t!("auth.add_to").into_owned()))
                            .child(div().w(px(160.)).child(Select::new(&self.add_to).small().id("auth-add-to"))),
                    )
                    .into_any_element(),
                AuthType::Oauth2 => self.render_oauth2(cx),
            })
    }
}

impl AuthEditor {
    fn render_oauth2(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let o = self.oauth2();
        let now = reqlo_core::now_ms();
        let (status, color) = match oauth2::token_state(o.cached_token.as_ref(), self.environment_id.as_deref(), now) {
            TokenState::Missing => (t!("auth.no_token").into_owned().to_owned(), muted),
            TokenState::Expired => {
                let renews = o.grant_type == OAuth2GrantType::ClientCredentials
                    || o.cached_token.as_ref().is_some_and(|t| t.refresh_token.is_some());
                let text =
                    if renews { t!("auth.expired_renews").into_owned() } else { t!("auth.expired").into_owned() };
                (text.to_owned(), theme.warning)
            }
            TokenState::OtherEnvironment => (t!("auth.other_env").into_owned().to_owned(), theme.warning),
            TokenState::Valid { expires_at } => (
                match expires_at {
                    Some(at) => t!("auth.valid_until", at = clock(at)).into_owned(),
                    None => t!("auth.valid_forever").into_owned().to_owned(),
                },
                theme.success,
            ),
        };
        let code_grant = o.grant_type == OAuth2GrantType::AuthorizationCode;
        let redirect = oauth2::redirect_uri();
        let has_token = o.cached_token.is_some();

        let token_row = match self.token_busy {
            Some(busy) => h_flex()
                .gap_2()
                .child(Button::new("oauth-busy").small().loading(true).label(match busy {
                    TokenBusy::Fetching => t!("auth.getting").into_owned(),
                    TokenBusy::SigningIn => t!("auth.waiting_browser").into_owned(),
                }))
                .child(
                    Button::new("oauth-cancel")
                        .small()
                        .ghost()
                        .label(t!("common.cancel").into_owned())
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(AuthEvent::CancelToken))),
                ),
            None => h_flex()
                .gap_2()
                .child(
                    Button::new("get-token")
                        .small()
                        .primary()
                        .label(t!("auth.get_token").into_owned())
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(AuthEvent::GetToken))),
                )
                .when(has_token, |el| {
                    el.child(
                        Button::new("clear-token")
                            .small()
                            .ghost()
                            .label(t!("auth.forget").into_owned())
                            .on_click(cx.listener(|this, _, _, cx| this.set_token(None, cx))),
                    )
                }),
        };

        let pair = |a: Div, b: Div| h_flex().gap_3().items_start().child(a.flex_1()).child(b.flex_1());
        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_3()
                            .child(div().flex_1().text_sm().text_color(color).child(status))
                            .child(token_row),
                    )
                    .child(div().text_xs().text_color(muted).child(
                        "Sent as the Authorization header. An expired token is renewed before the next send: \
                         client credentials are fetched again, and a refresh token is used when the provider \
                         gave one.",
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child(t!("auth.grant").into_owned()))
                    .child(div().w(px(200.)).child(Select::new(&self.grant).small().id("oauth-grant"))),
            )
            .when(code_grant, |el| {
                el.child(pair(
                    self.field("Auth URL", &self.auth_url, false, cx),
                    v_flex()
                        .gap_1()
                        .child(div().text_xs().text_color(muted).child(t!("auth.redirect").into_owned()))
                        .child(
                            h_flex()
                                .gap_1()
                                .child(
                                    div()
                                        .flex_1()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(theme.radius)
                                        .bg(theme.muted)
                                        .font_family(theme.mono_font_family.clone())
                                        .text_sm()
                                        .child(redirect.clone()),
                                )
                                .child(
                                    Button::new("copy-redirect")
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::Copy)
                                        .tooltip(t!("auth.copy").into_owned())
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(redirect.clone()))
                                        }),
                                ),
                        ),
                ))
            })
            .child(pair(
                self.field("Token URL", &self.token_url, false, cx),
                self.field("Scope", &self.scope, false, cx),
            ))
            .child(pair(
                self.field("Client ID", &self.client_id, false, cx),
                self.field("Client secret", &self.client_secret, true, cx),
            ))
            .when(code_grant, |el| {
                el.child(div().text_xs().text_color(muted).child(
                    "Get new access token opens the sign-in page in your browser; Reqlo listens on the redirect \
                     URI for the answer and exchanges the code (with PKCE) for a token.",
                ))
            })
            .into_any_element()
    }
}

/// A time of day, in local time.
fn clock(at: reqlo_core::model::Millis) -> String {
    jiff::Timestamp::from_millisecond(at)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string())
        .unwrap_or_default()
}
