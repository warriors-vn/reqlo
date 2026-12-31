//! The main window: the collection tree on the left, the open request and its
//! response on the right.

mod backup;
pub(crate) mod certs;
mod compare_example;
pub(crate) mod cookies;
mod depends;
mod env_compare;
mod env_files;
mod git_history;
mod git_sync;
pub mod keys;
mod load;
mod menu;
mod mock;
mod onboarding;
mod palette;
mod picks;
mod postman_dump;
mod preview;
pub(crate) mod proxy;
mod record;
mod replace;
mod run;
mod sealed;
mod search;
mod secrets;
mod settings;
mod spec_sync;
mod tabs;
mod throttle;
mod tree;
mod update;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, IndexPath, Selectable as _, Sizable as _, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    resizable::{h_resizable, resizable_panel, v_resizable},
    select::{SearchableVec, Select, SelectEvent, SelectState},
    v_flex,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::export::Export;
use reqlo_core::import::{self, Source};
use reqlo_core::model::*;
use reqlo_core::oauth2::{self, Pkce, Renewal};
use reqlo_core::{Ancestors, check, inherit, redact, resolve, script};
use reqlo_store::{HISTORY_LIMIT, Store, WorkspaceData};
use rust_i18n::t;

use crate::assets::Ph;
use crate::auth_editor::{AuthEditor, AuthEvent, TokenBusy};
use crate::code_view::CodeView;
use crate::curl_import::CurlImport;
use crate::docs_view::{DocsEvent, DocsView};
use crate::history_view::{HistoryEvent, HistoryView, saved_response};
use crate::i18n::plural;
use crate::kv_editor::{KvEditor, KvEvent};
use crate::net::{InFlight, Net, Response};
use crate::request_editor::{Phase, RequestEditor, RequestEvent};
use crate::response_view::{ResponseEvent, ResponseView};
use crate::runner_view::RunnerView;
use crate::theme::request_badge;
use crate::var_suggest::VarSource;
use crate::ws_console::{WsConsole, WsConsoleEvent};
use reqlo_core::tree::DropOn;
use tree::TreeDrag;

type Choice = SelectState<SearchableVec<SharedString>>;

fn no_environment() -> SharedString {
    t!("workbench.no_environment").into_owned().into()
}

#[derive(Clone, PartialEq)]
pub(crate) enum Main {
    Empty,
    Request(String),
    Collection(String),
    Folder(String),
    Environment(String),
    Globals,
    History,
    Runner,
}

impl Main {
    /// A request, collection, folder or environment: something with a name.
    fn is_item(&self) -> bool {
        matches!(self, Main::Request(_) | Main::Collection(_) | Main::Folder(_) | Main::Environment(_))
    }
}

pub struct Workbench {
    store: Store,
    data: WorkspaceData,
    net: Net,
    active_env: Option<String>,
    main: Main,
    editor: Entity<RequestEditor>,
    response: Entity<ResponseView>,
    ws_console: Entity<WsConsole>,
    history: Entity<HistoryView>,
    runner: Entity<RunnerView>,
    run: Option<run::Run>,
    /// The collection served on localhost, if any.
    mock: Option<mock::Running>,
    recording: Option<record::Recording>,
    /// Counts runs, so a stopped one's late answers are ignored.
    run_generation: u64,
    /// The request the run is waiting on.
    run_flight: Option<InFlight>,
    /// What Run Again runs.
    last_run_target: Option<Main>,
    /// Collections and folders run on a timer while the app is open: every
    /// so many minutes, and when next.
    schedules: HashMap<String, (u32, std::time::Instant)>,
    /// Per synced collection: a hash of what was last written, and the error
    /// if that write failed.
    git_synced: HashMap<String, (u64, Option<String>)>,
    /// Opened from another window: no background work of its own.
    secondary: bool,
    /// The store's data version when last loaded, to notice another
    /// window's changes.
    data_version: i64,
    /// The request whose send-first requests just went, so it goes itself.
    sent_first: Option<String>,
    /// The requests open as tabs, in order.
    tabs: Vec<String>,
    /// The tab strip's scroll position: opening a tab brings it into view.
    tab_scroll: ScrollHandle,
    /// The request opened last, previewed on the variables pages.
    last_request: Option<String>,
    /// Holds focus when no field does, so shortcuts still reach the
    /// workbench.
    focus: FocusHandle,
    appearance: settings::Appearance,
    /// The interface's text size, which zooming changes.
    font_size: f32,
    /// The accent colour picked in Settings, if any.
    accent: Option<&'static str>,
    onboarding: onboarding::Onboarding,
    /// The request being sent; no handle yet while its pre-request script runs.
    in_flight: Option<(String, Option<InFlight>)>,
    /// A Get New Access Token in progress, and the auth form showing it.
    token_job: Option<(Entity<AuthEditor>, InFlight)>,
    responses: HashMap<String, Response>,
    env_select: Entity<Choice>,
    collapsed: HashSet<String>,
    /// A delete waiting for its second click.
    confirm_delete: Option<String>,
    /// Requests picked in the sidebar to delete or move together, and the
    /// one a Shift click picks from.
    picked: Vec<String>,
    pick_anchor: Option<String>,
    /// The sidebar tree's scroll position, which a drag near its top or
    /// bottom edge moves.
    tree_scroll: UniformListScrollHandle,
    /// How far each tick of a drag's edge scrolling moves the tree, and the
    /// loop that ticks while it is not zero.
    tree_autoscroll: Pixels,
    tree_autoscroll_task: Option<Task<()>>,
    /// The tree takes the arrow keys when focused; the cursor is the row they
    /// move, by its section and what it opens. `tree_focused` is noted at
    /// render, for the rows to draw the cursor only while keys reach it.
    tree_focus: FocusHandle,
    tree_cursor: Option<(&'static str, Main)>,
    tree_focused: bool,
    /// Where the title bar was pressed, until the press turns into a window move.
    title_press: Option<Point<Pixels>>,
    // The settings page shared by collections, folders, environments and
    // globals: a name, variables, and for containers headers and auth.
    title: Entity<InputState>,
    /// Filters the sidebar's requests by name or URL.
    search: Entity<InputState>,
    variables: Entity<KvEditor>,
    default_headers: Entity<KvEditor>,
    default_auth: Entity<AuthEditor>,
    /// A collection's or folder's notes.
    docs: Entity<DocsView>,
    git_panel: Entity<crate::git_panel::GitPanel>,
    loading_settings: bool,
    sidebar_hidden: bool,
    request_collapsed: bool,
    code_lang: std::rc::Rc<std::cell::Cell<reqlo_core::snippet::Lang>>,
    _subscriptions: Vec<Subscription>,
}

impl Workbench {
    pub fn new(store: Store, secondary: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = store
            .setting("activeWorkspace")
            .ok()
            .flatten()
            .and_then(|id| store.get::<Workspace>(&id).ok().flatten())
            .map(Ok)
            .unwrap_or_else(|| store.ensure_workspace())
            .expect("open the workspace");
        let data = store.load(workspace).expect("load the workspace");
        let active_env = store
            .setting(&format!("activeEnvironment:{}", data.workspace.id))
            .ok()
            .flatten()
            .filter(|id| data.environments.iter().any(|e| &e.id == id));

        let editor = cx.new(|cx| RequestEditor::new(window, cx));
        let this = cx.weak_entity();
        cx.set_global(VarSource(Rc::new(move |cx: &App| {
            this.upgrade()
                .map(|w| {
                    let dynamic = reqlo_core::template::DYNAMIC.iter().map(|n| n.to_string());
                    w.read(cx).token_vars().into_keys().chain(dynamic).collect()
                })
                .unwrap_or_default()
        })));
        let response = cx.new(|cx| ResponseView::new(window, cx).mockable());
        let ws_console = cx.new(|cx| WsConsole::new(window, cx));
        let history = cx.new(|cx| HistoryView::new(window, cx));
        let runner = cx.new(|cx| RunnerView::new(window, cx));
        let env_select = cx.new(|cx| SelectState::new(SearchableVec::new(vec![no_environment()]), None, window, cx));
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings.name").into_owned()));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("sidebar.search").into_owned()));
        let variables =
            cx.new(|cx| KvEditor::new("variables", &[], &t!("words.variable"), &t!("words.value"), window, cx));
        let default_headers =
            cx.new(|cx| KvEditor::new("default-headers", &[], &t!("words.header"), &t!("words.value"), window, cx));
        let default_auth = cx.new(|cx| AuthEditor::new(false, window, cx));
        let docs = cx.new(|cx| DocsView::new(window, cx));
        let git_panel = cx.new(|cx| crate::git_panel::GitPanel::new(window, cx));

        let subs = vec![
            cx.subscribe_in(&editor, window, Self::on_request_event),
            cx.subscribe_in(&history, window, Self::on_history_event),
            cx.subscribe_in(&runner, window, Self::on_runner_event),
            cx.subscribe_in(&response, window, Self::on_response_event),
            cx.subscribe_in(&ws_console, window, |this, _, event: &WsConsoleEvent, _, cx| {
                let WsConsoleEvent::Status(id, status) = event;
                if this.main == Main::Request(id.clone()) {
                    this.editor.update(cx, |e, cx| e.set_ws_status(*status, cx));
                }
                cx.notify();
            }),
            cx.subscribe_in(&env_select, window, |this, _, event: &SelectEvent<SearchableVec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(choice) = event;
                let id = choice
                    .as_ref()
                    .and_then(|name| this.data.environments.iter().find(|e| e.name == name.as_ref()))
                    .map(|e| e.id.clone());
                this.set_active_env(id, cx);
            }),
            cx.subscribe_in(&title, window, |this, _, e: &InputEvent, window, cx| {
                if let InputEvent::Change = e {
                    this.save_settings(window, cx);
                }
            }),
            cx.subscribe_in(&search, window, |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::Change => cx.notify(),
                // Enter takes the keys from the search to its first result.
                InputEvent::PressEnter { .. } => this.focus_tree(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&variables, window, |this, _, _: &KvEvent, window, cx| this.save_settings(window, cx)),
            cx.subscribe_in(&default_headers, window, |this, _, _: &KvEvent, window, cx| {
                this.save_settings(window, cx)
            }),
            cx.subscribe_in(&default_auth, window, Self::on_auth_event),
            cx.subscribe_in(&docs, window, |this, _, _: &DocsEvent, window, cx| this.save_settings(window, cx)),
            cx.subscribe_in(&git_panel, window, |this, _, crate::git_panel::Pulled(dir), window, cx| {
                this.import_dir(dir, window, cx)
            }),
        ];

        let mut this = Self {
            store,
            data,
            net: Net::new(),
            active_env,
            main: Main::Empty,
            editor,
            response,
            ws_console,
            history,
            runner,
            run: None,
            run_generation: 0,
            mock: None,
            recording: None,
            run_flight: None,
            last_run_target: None,
            schedules: HashMap::new(),
            git_synced: HashMap::new(),
            secondary,
            data_version: 0,
            sent_first: None,
            tabs: Vec::new(),
            tab_scroll: ScrollHandle::new(),
            last_request: None,
            focus: cx.focus_handle(),
            appearance: settings::Appearance::System,
            font_size: settings::DEFAULT_FONT_SIZE,
            accent: None,
            onboarding: onboarding::Onboarding::default(),
            in_flight: None,
            token_job: None,
            responses: HashMap::new(),
            env_select,
            collapsed: HashSet::new(),
            confirm_delete: None,
            picked: Vec::new(),
            pick_anchor: None,
            tree_scroll: UniformListScrollHandle::new(),
            tree_autoscroll: px(0.),
            tree_autoscroll_task: None,
            tree_focus: cx.focus_handle(),
            tree_cursor: None,
            tree_focused: false,
            title_press: None,
            title,
            search,
            variables,
            default_headers,
            default_auth,
            docs,
            git_panel,
            loading_settings: false,
            sidebar_hidden: false,
            request_collapsed: false,
            code_lang: Default::default(),
            _subscriptions: subs,
        };
        this.load_cookies();
        this.load_proxy();
        this.load_throttle();
        this.load_certs();
        let request_auth = this.editor.read(cx).auth_editor();
        this._subscriptions.push(cx.subscribe_in(&request_auth, window, Self::on_auth_event));
        this.appearance = settings::Appearance::load(&this.store);
        this.onboarding = onboarding::Onboarding::load(&this.store, &this.data.workspace.id);
        this.font_size = settings::load_font_size(&this.store);
        this.accent = settings::load_accent(&this.store);
        this.apply_look(window, cx);
        this._subscriptions.push(cx.observe_window_appearance(window, Self::on_system_appearance));
        this.refresh_env_select(window, cx);
        this.restore_runner_options(window, cx);
        this.data_version = this.store.data_version();
        this.start_git_sync(window, cx);
        if !secondary {
            this.start_backups(window, cx);
            this.check_for_update(window, cx);
            this.restore_tabs();
        }
        this.prune_tabs();
        this.focus.focus(window, cx);
        // When the focused control goes away (a file picker's button replaced by
        // the file it chose, a closed menu), focus comes back here so the
        // shortcuts keep working.
        this._subscriptions.push(cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx)));
        if let Some(id) = this.store.setting("openRequest").ok().flatten()
            && this.data.requests.iter().any(|r| r.id == id)
        {
            this.open(Main::Request(id), window, cx);
        }
        this
    }

    fn notify_error(&self, message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        window.push_notification(Notification::error(message), cx);
    }

    pub(super) fn collapse_request(&mut self, on: bool, cx: &mut Context<Self>) {
        self.request_collapsed = on;
        self.editor.update(cx, |e, cx| e.set_collapsed(on, cx));
        cx.notify();
    }

    /// Stars or unstars a request; starred ones are listed under Favorites.
    pub(super) fn toggle_favorite(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.data.requests.iter_mut().find(|r| r.id == id) else { return };
        r.favorite = if r.favorite == Some(true) { None } else { Some(true) };
        let (r, favorite) = (r.clone(), r.favorite);
        self.persist(&r, window, cx);
        if self.main == Main::Request(id.to_owned()) {
            self.editor.update(cx, |e, _| e.set_favorite(favorite));
        }
        cx.notify();
    }

    fn persist<T: reqlo_store::Doc>(&self, doc: &T, window: &mut Window, cx: &mut App) {
        if let Err(e) = self.store.put(doc) {
            self.notify_error(t!("notice.save_failed", error = e).into_owned(), window, cx);
        }
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.store.load(self.data.workspace.clone()) {
            Ok(data) => self.data = data,
            Err(e) => self.notify_error(t!("notice.load_failed", error = e).into_owned(), window, cx),
        }
        if !self.active_env.as_ref().is_some_and(|id| self.data.environments.iter().any(|e| &e.id == id)) {
            self.active_env = None;
        }
        self.refresh_env_select(window, cx);
        self.refresh_runs(cx);
        self.prune_tabs();
        self.prune_picks();
        self.check_onboarding(window, cx);
        cx.notify();
    }

    // ---- environments ----

    /// The auth forms compare a cached token's environment with this one.
    fn sync_auth_environment(&self, cx: &mut Context<Self>) {
        let env = self.active_env.clone();
        for editor in [self.editor.read(cx).auth_editor(), self.default_auth.clone()] {
            editor.update(cx, |a, cx| a.set_environment(env.clone(), cx));
        }
    }

    fn refresh_env_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_auth_environment(cx);
        let mut names = vec![no_environment()];
        names.extend(self.data.environments.iter().map(|e| SharedString::from(e.name.clone())));
        let selected = self
            .active_env
            .as_ref()
            .and_then(|id| self.data.environments.iter().position(|e| &e.id == id))
            .map(|ix| ix + 1)
            .unwrap_or(0);
        self.env_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(names), window, cx);
            s.set_selected_index(Some(IndexPath::new(selected)), window, cx);
        });
    }

    fn set_active_env(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.active_env = id;
        self.sync_auth_environment(cx);
        let key = format!("activeEnvironment:{}", self.data.workspace.id);
        let _ = self.store.set_setting(&key, self.active_env.as_deref());
        cx.notify();
    }

    fn active_environment(&self) -> Option<&Environment> {
        self.active_env.as_ref().and_then(|id| self.data.environments.iter().find(|e| &e.id == id))
    }

    fn add_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.data.environments.len() + 1;
        let env = Environment {
            workspace_id: self.data.workspace.id.clone(),
            name: if n == 1 { "Development".into() } else { format!("Environment {n}") },
            variables: vec![Kv::new("baseUrl", "")],
            ..Environment::default()
        };
        self.persist(&env, window, cx);
        let id = env.id.clone();
        self.reload(window, cx);
        self.set_active_env(Some(id.clone()), cx);
        self.refresh_env_select(window, cx);
        self.open(Main::Environment(id), window, cx);
    }

    // ---- navigation ----

    fn ancestors_of(&self, request: &ApiRequest) -> Ancestors {
        Ancestors::of(
            request.collection_id.as_deref(),
            request.folder_id.as_deref(),
            &self.data.collections,
            &self.data.folders,
        )
    }

    fn request(&self, id: &str) -> Option<&ApiRequest> {
        self.data.requests.iter().find(|r| r.id == id)
    }

    fn open(&mut self, main: Main, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        if self.main != main {
            self.cancel_token(cx);
        }
        self.loading_settings = true;
        match &main {
            Main::Request(id) => {
                let Some(request) = self.request(id).cloned() else { return };
                self.add_tab(id);
                self.last_request = Some(id.clone());
                let ancestors = self.ancestors_of(&request);
                let auth_from = inherit::resolve_auth(&request.auth, &ancestors).1;
                let choices = self.send_first_choices(id);
                self.editor.update(cx, |e, cx| {
                    e.set_send_first_choices(choices);
                    e.load(&request, ancestors.contributions(), auth_from, window, cx)
                });
                let response = self.responses.get(id).cloned();
                let sending = self.in_flight.as_ref().is_some_and(|(rid, _)| rid == id);
                self.editor.update(cx, |e, cx| e.set_last_response(response.as_ref(), cx));
                let trend = self.store.trend(id, TREND_SENDS).unwrap_or_default();
                self.response.update(cx, |r, cx| {
                    r.set_trend(trend, cx);
                    r.set_response(response, window, cx);
                    r.set_sending(sending, cx);
                });
                self.editor.update(cx, |e, cx| e.set_sending(sending, cx));
                self.show_ws(&request, cx);
                let _ = self.store.set_setting("openRequest", Some(id));
            }
            Main::Collection(id) => {
                if let Some(c) = self.data.collections.iter().find(|c| &c.id == id).cloned() {
                    self.load_settings(&c.name, &c.defaults.variables, Some((&c.defaults, &c.docs)), window, cx);
                    let dir = c.git_sync.as_ref().map(std::path::PathBuf::from);
                    self.git_panel.update(cx, |g, cx| g.set_dir(dir, cx));
                }
            }
            Main::Folder(id) => {
                if let Some(f) = self.data.folders.iter().find(|f| &f.id == id).cloned() {
                    self.load_settings(&f.name, &f.defaults.variables, Some((&f.defaults, &f.docs)), window, cx);
                }
            }
            Main::Environment(id) => {
                if let Some(e) = self.data.environments.iter().find(|e| &e.id == id).cloned() {
                    self.load_settings(&e.name, &e.variables, None, window, cx);
                }
            }
            Main::Globals => {
                let globals = self.data.workspace.globals.clone();
                let name = self.data.workspace.name.clone();
                self.load_settings(&name, &globals, None, window, cx);
            }
            Main::History => self.refresh_history(window, cx),
            Main::Runner | Main::Empty => {}
        }
        self.loading_settings = false;
        self.main = main;
        self.reveal_in_tree(cx);
        cx.notify();
    }

    fn load_settings(
        &mut self,
        name: &str,
        variables: &[Kv],
        defaults: Option<(&RequestDefaults, &str)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = name.to_owned();
        self.title.update(cx, |s, cx| s.set_value(name, window, cx));
        self.variables.update(cx, |s, cx| s.set_items(variables, window, cx));
        if let Some((d, docs)) = defaults {
            self.docs.update(cx, |s, cx| s.load(docs, window, cx));
            self.default_headers.update(cx, |s, cx| s.set_items(&d.headers, window, cx));
            self.default_auth.update(cx, |s, cx| s.set_auth(&d.auth, None, window, cx));
        }
    }

    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading_settings {
            return;
        }
        let name = self.title.read(cx).value().to_string();
        let variables = self.variables.read(cx).items(cx);
        let headers = self.default_headers.read(cx).items(cx);
        let auth = self.default_auth.read(cx).auth();
        let docs = self.docs.read(cx).text(cx);
        let update_defaults = |d: &mut RequestDefaults| {
            d.variables = variables.clone();
            d.headers = headers.clone();
            d.auth = auth.clone();
        };
        match self.main.clone() {
            Main::Collection(id) => {
                if let Some(c) = self.data.collections.iter_mut().find(|c| c.id == id) {
                    c.name = name;
                    c.docs = docs;
                    update_defaults(&mut c.defaults);
                    let c = c.clone();
                    self.persist(&c, window, cx);
                }
            }
            Main::Folder(id) => {
                if let Some(f) = self.data.folders.iter_mut().find(|f| f.id == id) {
                    f.name = name;
                    f.docs = docs;
                    update_defaults(&mut f.defaults);
                    let f = f.clone();
                    self.persist(&f, window, cx);
                }
            }
            Main::Environment(id) => {
                if let Some(e) = self.data.environments.iter_mut().find(|e| e.id == id) {
                    let renamed = e.name != name;
                    e.name = name;
                    e.variables = variables;
                    let e = e.clone();
                    self.persist(&e, window, cx);
                    if renamed {
                        self.refresh_env_select(window, cx);
                    }
                }
            }
            Main::Globals => {
                self.data.workspace.name = name;
                self.data.workspace.globals = variables;
                self.data.workspace.updated_at = now_ms();
                let ws = self.data.workspace.clone();
                self.persist(&ws, window, cx);
            }
            Main::Request(_) | Main::History | Main::Runner | Main::Empty => {}
        }
        cx.notify();
    }

    // ---- requests ----

    fn on_request_event(
        &mut self,
        _: &Entity<RequestEditor>,
        event: &RequestEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RequestEvent::Changed(request) => {
                let request = (**request).clone();
                self.persist(&request, window, cx);
                self.show_ws(&request, cx);
                if let Some(slot) = self.data.requests.iter_mut().find(|r| r.id == request.id) {
                    *slot = request;
                }
                cx.notify();
            }
            RequestEvent::Send => {
                let protocol = match &self.main {
                    Main::Request(id) => self.request(id).map(|r| r.protocol),
                    _ => None,
                };
                match protocol {
                    Some(Protocol::Websocket) => self.toggle_ws(window, cx),
                    Some(Protocol::Grpc) => self.send_grpc(window, cx),
                    _ => self.send(window, cx),
                }
            }
            RequestEvent::PasteCurl(text) => self.apply_curl(text, window, cx),
            RequestEvent::ShowCode => self.show_code(window, cx),
            RequestEvent::FetchSchema => self.fetch_schema(window, cx),
            RequestEvent::Collapse(on) => self.collapse_request(*on, cx),
            RequestEvent::Cancel => {
                if let Some((id, flight)) = self.in_flight.take() {
                    // A stream stopped by hand keeps what it had received.
                    let received = flight.as_ref().and_then(|f| {
                        f.cancel();
                        f.received()
                    });
                    let cancelled = received.unwrap_or_else(|| Response {
                        error: Some(t!("workbench.cancelled").into_owned()),
                        ..Response::default()
                    });
                    self.finish(id, cancelled, window, cx);
                }
            }
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_flight.is_some() {
            return;
        }
        let request = self.editor.update(cx, |e, cx| e.collect(cx));
        if request.url.trim().is_empty() && !request.mock.enabled {
            self.notify_error(t!("notice.need_url").into_owned(), window, cx);
            return;
        }
        self.persist(&request, window, cx);
        let ancestors = self.ancestors_of(&request);
        let vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
        let unread = reqlo_core::secret_ref::unread(&vars);
        if !unread.is_empty() {
            return self.read_secrets_then(unread, Some(request.id.clone()), Self::send, window, cx);
        }
        // A mock answers without the network, so it needs no token.
        if !request.mock.enabled && self.renew_token_then(&request, &ancestors, &vars, Self::send, window, cx) {
            return;
        }
        if self.send_first_then(&request, window, cx) {
            return;
        }
        let pre = &request.pre_request_script;
        if !pre.enabled || pre.source.trim().is_empty() {
            return self.dispatch(request, ancestors, vars, Vec::new(), window, cx);
        }

        let context = match pre_script_context(&request, &ancestors, &vars) {
            Ok(c) => c,
            Err(e) => return self.notify_error(e, window, cx),
        };
        let source = pre.source.clone();
        let id = request.id.clone();
        self.in_flight = Some((id.clone(), None));
        self.editor.update(cx, |e, cx| e.set_sending(true, cx));
        self.response.update(cx, |r, cx| r.set_sending(true, cx));
        let task = cx.background_spawn(async move { script::run_pre(&source, &context) });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Cancelled, or another send took over.
                if this.in_flight.as_ref().is_none_or(|(rid, flight)| rid != &id || flight.is_some()) {
                    return;
                }
                this.after_pre_script(request, ancestors, vars, outcome, window, cx);
            });
        })
        .detach();
    }

    /// Asks the open request's endpoint for its GraphQL schema, with the
    /// request's own URL, headers and auth, and hands it to the query editor.
    fn fetch_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::request_editor::SchemaState;
        use reqlo_core::graphql_schema::{INTROSPECTION_QUERY, Schema};
        let mut request = self.editor.update(cx, |e, cx| e.collect(cx));
        let id = request.id.clone();
        if request.url.trim().is_empty() {
            return self.schema_failed(&id, t!("notice.no_introspect_url").into_owned(), window, cx);
        }
        request.method = reqlo_core::model::HttpMethod::Post;
        request.body_type = reqlo_core::model::BodyType::Graphql;
        request.body_drafts.graphql.query = INTROSPECTION_QUERY.into();
        request.body_drafts.graphql.variables = "{}".into();
        request.body_drafts.graphql.operation_name = "IntrospectionQuery".into();
        request.body = INTROSPECTION_QUERY.into();
        request.mock.enabled = false;
        let ancestors = self.ancestors_of(&request);
        let vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
        let prepared = match self.prepare_send(&request, &ancestors, &vars, Vec::new()) {
            Ok(p) => p,
            Err(e) => return self.schema_failed(&id, e, window, cx),
        };
        self.editor.update(cx, |e, cx| e.set_schema(&id, SchemaState::Loading, cx));
        let (flight, rx) = self.net.send(prepared);
        cx.spawn_in(window, async move |this, cx| {
            let response = rx.await;
            drop(flight);
            let _ = this.update_in(cx, |this, window, cx| {
                let result = match response {
                    Err(_) => Err(t!("notice.cancelled").into_owned().to_owned()),
                    Ok(r) => match &r.error {
                        Some(e) => Err(e.clone()),
                        None if !r.is_ok() => {
                            Err(t!("notice.server_said", status = r.status, text = r.status_text).into_owned())
                        }
                        None => Schema::from_response(&String::from_utf8_lossy(&r.body)),
                    },
                };
                match result {
                    Ok(schema) => {
                        let note = t!("notice.schema_loaded", n = schema.user_type_count()).into_owned();
                        this.editor.update(cx, |e, cx| e.set_schema(&id, SchemaState::Ready(Rc::new(schema)), cx));
                        window.push_notification(Notification::success(note), cx);
                    }
                    Err(why) => this.schema_failed(&id, why, window, cx),
                }
            });
        })
        .detach();
    }

    fn schema_failed(&mut self, id: &str, why: String, window: &mut Window, cx: &mut Context<Self>) {
        let state = crate::request_editor::SchemaState::Failed(why.clone());
        self.editor.update(cx, |e, cx| e.set_schema(id, state, cx));
        self.notify_error(why, window, cx);
    }

    /// The request as it goes out, with the headers a pre-request script set.
    fn prepare_send(
        &self,
        request: &ApiRequest,
        ancestors: &Ancestors,
        vars: &reqlo_core::template::VarMap,
        script_headers: Vec<(String, String)>,
    ) -> Result<resolve::Prepared, String> {
        let mut prepared =
            resolve::prepare_with(request, ancestors, vars, reqlo_core::now_ms()).map_err(|e| e.to_string())?;
        for (key, value) in script_headers {
            resolve::set_header(&mut prepared.headers, &key, value);
        }
        if !prepared.missing_host.is_empty() && !request.mock.enabled {
            return Err(self.missing_host_message(&prepared.missing_host));
        }
        Ok(prepared)
    }

    fn missing_host_message(&self, missing: &[String]) -> String {
        let names = missing.iter().map(|n| format!("{{{{{n}}}}}")).collect::<Vec<_>>().join(", ");
        let where_ = match self.active_environment() {
            Some(e) => format!("the “{}” environment", e.name),
            None => "any environment (none is selected)".into(),
        };
        format!("{names} isn't defined in {where_}, so the URL has no host.")
    }

    // ---- OAuth 2.0 ----

    fn on_auth_event(
        &mut self,
        auth: &Entity<AuthEditor>,
        event: &AuthEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // The request editor saves its own; this is the defaults form.
            AuthEvent::Changed if *auth == self.default_auth => self.save_settings(window, cx),
            AuthEvent::Changed => {}
            AuthEvent::GetToken => self.get_token(auth.clone(), window, cx),
            AuthEvent::CancelToken => self.cancel_token(cx),
        }
    }

    fn cancel_token(&mut self, cx: &mut Context<Self>) {
        if let Some((auth, flight)) = self.token_job.take() {
            flight.cancel();
            auth.update(cx, |a, cx| a.set_token_busy(None, cx));
        }
    }

    /// The variables a form's `{{names}}` fill from: the open request's, or
    /// those of the collection or folder whose settings are open.
    fn token_vars(&self) -> reqlo_core::template::VarMap {
        let ancestors = match &self.main {
            Main::Request(id) => self.request(id).map(|r| self.ancestors_of(r)).unwrap_or_default(),
            Main::Folder(id) => self
                .data
                .folders
                .iter()
                .find(|f| &f.id == id)
                .map(|f| Ancestors::of(Some(&f.collection_id), Some(id), &self.data.collections, &self.data.folders))
                .unwrap_or_default(),
            Main::Collection(id) => Ancestors::of(Some(id), None, &self.data.collections, &self.data.folders),
            _ => Ancestors::default(),
        };
        resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment())
    }

    /// Get New Access Token: a client-credentials POST, or a browser sign-in
    /// followed by the code exchange.
    fn get_token(&mut self, auth: Entity<AuthEditor>, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_token(cx);
        let config = auth.read(cx).oauth2();
        let r = oauth2::resolve_config(&config, &self.token_vars());
        let owner = self.main.clone();
        if config.grant_type == OAuth2GrantType::ClientCredentials {
            match oauth2::client_credentials_form(&r) {
                Ok(form) => self.fetch_token(auth, owner, r.token_url, form, None, window, cx),
                Err(e) => self.notify_error(e, window, cx),
            }
            return;
        }
        let pkce = Pkce::new();
        let url = match oauth2::authorize_url(&r, &pkce) {
            Ok(url) => url,
            Err(e) => return self.notify_error(e, window, cx),
        };
        let (flight, answer) = match self.net.listen_for_sign_in(pkce.state.clone()) {
            Ok(listening) => listening,
            Err(e) => return self.notify_error(e, window, cx),
        };
        open_in_browser(&url, cx);
        auth.update(cx, |a, cx| a.set_token_busy(Some(TokenBusy::SigningIn), cx));
        self.token_job = Some((auth.clone(), flight));
        cx.spawn_in(window, async move |this, cx| {
            // Dropped when cancelled.
            let Ok(answer) = answer.await else { return };
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(code) => {
                    let form = oauth2::code_form(&r, &code, &pkce.verifier);
                    this.fetch_token(auth, owner, r.token_url.clone(), form, None, window, cx);
                }
                Err(e) => {
                    this.cancel_token(cx);
                    this.notify_error(e, window, cx);
                }
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_token(
        &mut self,
        auth: Entity<AuthEditor>,
        owner: Main,
        token_url: String,
        form: Vec<(String, String)>,
        previous: Option<OAuth2CachedToken>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (flight, response) = self.net.send(oauth2::token_request(&token_url, &form));
        auth.update(cx, |a, cx| a.set_token_busy(Some(TokenBusy::Fetching), cx));
        self.token_job = Some((auth, flight));
        let environment = self.active_env.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(response) = response.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.cancel_token(cx);
                match read_token(&response, environment.as_deref(), previous.as_ref()) {
                    // The form's status line says it arrived.
                    Ok(token) => this.store_token(owner, token, window, cx),
                    Err(e) => this.notify_error(e, window, cx),
                }
            });
        })
        .detach();
    }

    /// Saves a token in the auth it belongs to. A form showing that auth gets
    /// it too, or its next save would put the old one back.
    fn store_token(&mut self, owner: Main, token: OAuth2CachedToken, window: &mut Window, cx: &mut Context<Self>) {
        if self.main == owner {
            let form = match owner {
                Main::Request(_) => self.editor.read(cx).auth_editor(),
                _ => self.default_auth.clone(),
            };
            form.update(cx, |a, cx| a.set_token(Some(token), cx));
            return;
        }
        let set = |auth: &mut Auth| auth.oauth2.get_or_insert_default().cached_token = Some(token.clone());
        match &owner {
            Main::Request(id) => {
                if let Some(r) = self.data.requests.iter_mut().find(|r| &r.id == id) {
                    set(&mut r.auth);
                    let r = r.clone();
                    self.persist(&r, window, cx);
                }
            }
            Main::Folder(id) => {
                if let Some(f) = self.data.folders.iter_mut().find(|f| &f.id == id) {
                    set(&mut f.defaults.auth);
                    let f = f.clone();
                    self.persist(&f, window, cx);
                }
            }
            Main::Collection(id) => {
                if let Some(c) = self.data.collections.iter_mut().find(|c| &c.id == id) {
                    set(&mut c.defaults.auth);
                    let c = c.clone();
                    self.persist(&c, window, cx);
                }
            }
            _ => {}
        }
    }

    /// Renews the request's expired OAuth token, then runs `then` again.
    /// Returns whether it took over: a renewal is under way, or it failed.
    fn renew_token_then(
        &mut self,
        request: &ApiRequest,
        ancestors: &Ancestors,
        vars: &reqlo_core::template::VarMap,
        then: fn(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let TokenRenewal { owner, token_url, form, previous } = match token_renewal(request, ancestors, vars) {
            Ok(Some(renewal)) => renewal,
            Ok(None) => return false,
            Err(e) => {
                self.notify_error(e, window, cx);
                return true;
            }
        };
        let (flight, response) = self.net.send(oauth2::token_request(&token_url, &form));
        let id = request.id.clone();
        self.in_flight = Some((id.clone(), Some(flight)));
        self.editor.update(cx, |e, cx| e.set_sending(true, cx));
        self.response.update(cx, |r, cx| r.set_sending(true, cx));
        let environment = self.active_env.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(response) = response.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.in_flight.as_ref().is_none_or(|(rid, _)| rid != &id) {
                    return;
                }
                this.in_flight = None;
                this.editor.update(cx, |e, cx| e.set_sending(false, cx));
                this.response.update(cx, |r, cx| r.set_sending(false, cx));
                match read_token(&response, environment.as_deref(), previous.as_ref()) {
                    Ok(token) => {
                        this.store_token(owner, token, window, cx);
                        then(this, window, cx);
                    }
                    Err(e) => this.notify_error(t!("notice.renew_failed", error = e).into_owned(), window, cx),
                }
            });
        })
        .detach();
        true
    }

    // ---- WebSocket ----

    /// Points the console at a WebSocket request, and the editor's Connect
    /// button at its connection.
    fn show_ws(&mut self, request: &ApiRequest, cx: &mut Context<Self>) {
        if request.protocol != Protocol::Websocket {
            return;
        }
        let has_url = !request.url.trim().is_empty();
        let status = self.ws_console.update(cx, |c, cx| {
            let ws = &request.websocket;
            let hint = if ws.mqtt.enabled {
                Some(t!("mqtt.compose").into_owned())
            } else {
                ws.socket_io.enabled.then(|| t!("sio.compose").into_owned())
            };
            c.show(&request.id, has_url, hint, &ws.message_drafts, cx);
            c.status(&request.id)
        });
        self.editor.update(cx, |e, cx| e.set_ws_status(status, cx));
    }

    /// Connects the open WebSocket request, or disconnects it.
    fn toggle_ws(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.editor.update(cx, |e, cx| e.collect(cx));
        if self.ws_console.read(cx).status(&request.id).is_live() {
            self.ws_console.update(cx, |c, cx| c.disconnect(&request.id, cx));
            return;
        }
        if request.url.trim().is_empty() {
            return self.notify_error(t!("notice.need_ws_url").into_owned(), window, cx);
        }
        self.persist(&request, window, cx);
        let ancestors = self.ancestors_of(&request);
        let vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
        if self.renew_token_then(&request, &ancestors, &vars, Self::toggle_ws, window, cx) {
            return;
        }
        let prepared = match reqlo_core::ws::prepare(&request, &ancestors, &vars, reqlo_core::now_ms()) {
            Ok(p) => p,
            Err(e) => return self.notify_error(e, window, cx),
        };
        if !prepared.missing_host.is_empty() {
            return self.notify_error(self.missing_host_message(&prepared.missing_host), window, cx);
        }
        if let Some(m) = prepared.mqtt {
            let options = reqlo_http::mqtt::MqttOptions {
                url: prepared.url.clone(),
                client_id: m.client_id,
                username: m.username,
                password: m.password,
                topics: reqlo_http::mqtt::parse_topics(&m.topics, m.qos),
                qos: m.qos,
                retain: m.retain,
            };
            let connection = self.net.connect_mqtt(options);
            self.ws_console.update(cx, |c, cx| c.attach(&request.id, prepared.url, connection, window, cx));
            return;
        }
        if !prepared.url.starts_with("ws://") && !prepared.url.starts_with("wss://") {
            let message = format!("{} has no host to connect to. Start it with ws:// or wss://.", prepared.url);
            return self.notify_error(message, window, cx);
        }
        let target = reqlo_http::ws::WsTarget {
            url: prepared.url.clone(),
            headers: prepared.headers,
            protocols: prepared.protocols,
            ..Default::default()
        };
        let socket_io = prepared.socket_io.map(|s| reqlo_http::socketio::SioOptions {
            path: s.path,
            auth: s.auth,
            listen: s.listen,
        });
        let connection = self.net.connect_ws(target, socket_io);
        self.ws_console.update(cx, |c, cx| c.attach(&request.id, prepared.url, connection, window, cx));
    }

    // ---- gRPC ----

    /// Calls the open gRPC request's method, showing the reply like a
    /// response.
    fn send_grpc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_flight.is_some() {
            return;
        }
        let request = self.editor.update(cx, |e, cx| e.collect(cx));
        if request.url.trim().is_empty() {
            return self.notify_error(t!("grpc.need_address").into_owned(), window, cx);
        }
        self.persist(&request, window, cx);
        let ancestors = self.ancestors_of(&request);
        let vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
        if self.renew_token_then(&request, &ancestors, &vars, Self::send_grpc, window, cx) {
            return;
        }
        let prepared = reqlo_core::grpc::prepare(&request, &ancestors, &vars, reqlo_core::now_ms())
            .and_then(|p| reqlo_core::grpc::compile(&request.grpc.protos).map(|pool| (p, pool)));
        let (prepared, pool) = match prepared {
            Ok(p) => p,
            Err(e) => return self.notify_error(e, window, cx),
        };
        if !prepared.missing_host.is_empty() {
            return self.notify_error(self.missing_host_message(&prepared.missing_host), window, cx);
        }
        let id = request.id.clone();
        let (flight, result) = self.net.grpc(prepared, pool);
        self.in_flight = Some((id.clone(), Some(flight)));
        self.editor.update(cx, |e, cx| e.set_sending(true, cx));
        self.response.update(cx, |r, cx| r.set_sending(true, cx));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(response) = result.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.in_flight.as_ref().is_none_or(|(rid, _)| rid != &id) {
                    return;
                }
                this.in_flight = None;
                this.response.update(cx, |r, cx| r.set_sending(false, cx));
                this.finish(id, response, window, cx);
            });
        })
        .detach();
    }

    fn after_pre_script(
        &mut self,
        request: ApiRequest,
        ancestors: Ancestors,
        mut vars: reqlo_core::template::VarMap,
        outcome: script::Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let error = outcome.error.clone();
        let headers = outcome.headers.clone();
        let environment = outcome.environment.clone();
        if self.main == Main::Request(request.id.clone()) {
            self.editor.update(cx, |e, cx| e.set_script_run(Phase::Pre, Some(outcome), cx));
        }
        if let Some(e) = error {
            self.in_flight = None;
            self.editor.update(cx, |e, cx| e.set_sending(false, cx));
            self.response.update(cx, |r, cx| r.set_sending(false, cx));
            return self.notify_error(t!("notice.pre_script_failed", error = e).into_owned(), window, cx);
        }
        vars.extend(environment.iter().cloned());
        if let Some(note) = self.save_script_variables(&environment, window, cx) {
            window.push_notification(note, cx);
        }
        self.dispatch(request, ancestors, vars, headers, window, cx);
    }

    /// Keeps what a script set in the active environment; the warning to
    /// show when there's none to keep it in.
    fn save_script_variables(
        &mut self,
        values: &[(String, String)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Notification> {
        if values.is_empty() {
            return None;
        }
        let names = values.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ");
        let Some(env_id) = self.active_env.clone() else {
            return Some(Notification::warning(t!("notice.script_no_env", names = names).into_owned()));
        };
        let env = self.data.environments.iter_mut().find(|e| e.id == env_id)?;
        check::merge_variables(&mut env.variables, values);
        let env = env.clone();
        self.persist(&env, window, cx);
        if self.main == Main::Environment(env_id.clone()) {
            self.open(Main::Environment(env_id), window, cx);
        }
        None
    }

    /// Sends the request with `vars`, plus headers a pre-request script set.
    fn dispatch(
        &mut self,
        request: ApiRequest,
        ancestors: Ancestors,
        vars: reqlo_core::template::VarMap,
        script_headers: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stop = |this: &mut Self, message: String, window: &mut Window, cx: &mut Context<Self>| {
            this.in_flight = None;
            this.editor.update(cx, |e, cx| e.set_sending(false, cx));
            this.response.update(cx, |r, cx| r.set_sending(false, cx));
            this.notify_error(message, window, cx)
        };
        let prepared = match self.prepare_send(&request, &ancestors, &vars, script_headers) {
            Ok(p) => p,
            Err(e) => return stop(self, e, window, cx),
        };

        let id = request.id.clone();
        let (flight, result) = self.transmit(&request, &prepared);
        if let Some(live) = flight.live.clone() {
            self.watch_live(id.clone(), live, window, cx);
        }
        self.in_flight = Some((id.clone(), Some(flight)));
        self.editor.update(cx, |e, cx| e.set_sending(true, cx));
        self.response.update(cx, |r, cx| r.set_sending(true, cx));

        let env = self.active_environment().map(|e| (e.id.clone(), e.name.clone()));
        let workspace_id = self.data.workspace.id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(response) = result.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.in_flight.as_ref().is_none_or(|(rid, _)| rid != &id) {
                    return;
                }
                this.in_flight = None;
                let entry = history_entry(&request, &prepared, &response, &workspace_id, env);
                if let Err(e) = this.store.add_history(&entry) {
                    eprintln!("reqlo: history not saved: {e}");
                }
                this.note_sent(window, cx);
                if this.main == Main::History {
                    this.refresh_history(window, cx);
                }
                if let Some(note) = this.apply_extracts(&request, &response, window, cx) {
                    window.push_notification(note, cx);
                }
                this.run_post_script(&request, &prepared, &vars, &response, window, cx);
                this.finish(id, response, window, cx);
            });
        })
        .detach();
    }

    fn on_response_event(
        &mut self,
        _: &Entity<ResponseView>,
        event: &ResponseEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ResponseEvent::SaveAsMock { status, content_type, body } = event else {
            if let ResponseEvent::Compare { status, content_type, body } = event {
                self.compare_with_example(*status, content_type, body, window, cx);
            }
            return;
        };
        let Main::Request(id) = &self.main else { return };
        if self.request(id).is_none() {
            return;
        }
        // Saved as one more example, so nothing is replaced.
        let (status, content_type, body) = (*status, content_type.clone(), body.clone());
        self.editor.update(cx, |e, cx| e.save_as_mock(status, content_type, body, window, cx));
    }

    /// Shows the body of the send `live` belongs to as it arrives, while that
    /// send is still the one in flight.
    fn watch_live(
        &self,
        id: String,
        live: std::sync::Arc<std::sync::Mutex<crate::net::Live>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let mut seen = 0;
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
                let going = this.update_in(cx, |this, _, cx| {
                    let ours = this.in_flight.as_ref().is_some_and(|(rid, flight)| {
                        rid == &id
                            && flight
                                .as_ref()
                                .and_then(|f| f.live.as_ref())
                                .is_some_and(|l| std::sync::Arc::ptr_eq(l, &live))
                    });
                    if !ours {
                        return false;
                    }
                    if this.main != Main::Request(id.clone()) {
                        // Shown again from the start when it's reopened.
                        seen = 0;
                        return true;
                    }
                    let live = live.lock().unwrap();
                    if live.version != seen {
                        seen = live.version;
                        let view = crate::response_view::LiveBody {
                            content_type: live.content_type.clone(),
                            text: String::from_utf8_lossy(&live.body).into_owned(),
                            size: live.size,
                        };
                        this.response.update(cx, |r, cx| r.set_live(view, cx));
                    }
                    true
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Sends the request, or has its mock answer instead.
    fn transmit(
        &self,
        request: &ApiRequest,
        prepared: &resolve::Prepared,
    ) -> (crate::net::InFlight, futures_channel::oneshot::Receiver<Response>) {
        let graphql = &request.body_drafts.graphql;
        if request.mock.enabled {
            self.net.mock(&request.mock, prepared.url.clone())
        } else if request.body_type == reqlo_core::model::BodyType::Graphql
            && reqlo_core::graphql_ws::is_subscription(&graphql.query, &graphql.operation_name)
        {
            self.net.subscribe(prepared.clone())
        } else {
            self.net.send(prepared.clone())
        }
    }

    /// Runs the post-response script, if any, beside the response: a failing
    /// script never hides the response, which is real either way.
    fn run_post_script(
        &mut self,
        request: &ApiRequest,
        prepared: &resolve::Prepared,
        vars: &reqlo_core::template::VarMap,
        response: &Response,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let post = &request.post_response_script;
        if !post.enabled || post.source.trim().is_empty() {
            if self.main == Main::Request(request.id.clone()) {
                self.editor.update(cx, |e, cx| e.set_script_run(Phase::Post, None, cx));
            }
            return;
        }
        let (context, received) = post_script_context(prepared, vars, response);
        let source = post.source.clone();
        let id = request.id.clone();
        let task = cx.background_spawn(async move { script::run_post(&source, &context, &received) });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(e) = &outcome.error {
                    window.push_notification(
                        Notification::warning(t!("notice.post_script_failed", error = e).into_owned()),
                        cx,
                    );
                } else if let Some(note) = this.save_script_variables(&outcome.environment, window, cx) {
                    window.push_notification(note, cx);
                }
                if let Some(r) = this.responses.get_mut(&id) {
                    r.visual = outcome.visual.clone();
                }
                if this.main == Main::Request(id) {
                    let visual = outcome.visual.clone();
                    this.response.update(cx, |r, cx| r.set_visual(visual, cx));
                    this.editor.update(cx, |e, cx| e.set_script_run(Phase::Post, Some(outcome), cx));
                }
            });
        })
        .detach();
    }

    fn finish(&mut self, id: String, response: Response, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_cookies();
        self.responses.insert(id.clone(), response.clone());
        let trend = self.store.trend(&id, TREND_SENDS).unwrap_or_default();
        if self.main == Main::Request(id) {
            self.editor.update(cx, |e, cx| e.set_sending(false, cx));
            self.editor.update(cx, |e, cx| e.set_last_response(Some(&response), cx));
            self.response.update(cx, |r, cx| {
                r.set_trend(trend, cx);
                r.set_response(Some(response), window, cx)
            });
        }
        cx.notify();
    }

    /// Saves what the request's extract rules found in the response to the
    /// active environment; the note that says what happened.
    fn apply_extracts(
        &mut self,
        request: &ApiRequest,
        response: &Response,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Notification> {
        check::active_extracts(&request.extracts).next()?;
        let json = check::JsonBody::read(response.content_type(), &response.body);
        if json == check::JsonBody::NotJson {
            return None;
        }
        let Some(env_id) = self.active_env.clone() else {
            return Some(Notification::warning(t!("notice.need_env_extract").into_owned()));
        };
        let extracted = check::extract(&request.extracts, &json);
        let env = self.data.environments.iter_mut().find(|e| e.id == env_id)?;
        let name = env.name.clone();
        if !extracted.values.is_empty() {
            check::merge_variables(&mut env.variables, &extracted.values);
            let env = env.clone();
            self.persist(&env, window, cx);
            if self.main == Main::Environment(env_id.clone()) {
                self.open(Main::Environment(env_id), window, cx);
            }
        }
        let saved = extracted.values.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ");
        let missing = extracted.failed.join(", ");
        let note = match (saved.is_empty(), missing.is_empty()) {
            (_, true) => Notification::info(t!("notice.saved_vars", saved = saved, name = name).into_owned()),
            _ if json == check::JsonBody::TooLarge => {
                Notification::warning(t!("notice.too_large_extract", missing = missing).into_owned())
            }
            (true, false) => Notification::warning(t!("notice.not_found_extract", missing = missing).into_owned()),
            (false, false) => Notification::warning(
                t!("notice.saved_some_vars", saved = saved, name = name, missing = missing).into_owned(),
            ),
        };
        Some(note)
    }

    pub(super) fn next_position<'a>(positions: impl Iterator<Item = &'a f64>) -> f64 {
        positions.fold(-1.0f64, |a, b| a.max(*b)) + 1.0
    }

    fn new_request(
        &mut self,
        collection: Option<String>,
        folder: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_request_of(collection, folder, Protocol::Http, window, cx)
    }

    pub(super) fn new_request_of(
        &mut self,
        collection: Option<String>,
        folder: Option<String>,
        protocol: Protocol,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let siblings = self.data.requests.iter().filter(|r| r.collection_id == collection && r.folder_id == folder);
        let request = ApiRequest {
            workspace_id: self.data.workspace.id.clone(),
            protocol,
            position: Self::next_position(siblings.map(|r| &r.position)),
            collection_id: collection,
            folder_id: folder.clone(),
            ..ApiRequest::default()
        };
        if let Some(f) = folder {
            self.collapsed.remove(&f);
        }
        if let Some(c) = &request.collection_id {
            self.collapsed.remove(c);
        }
        self.persist(&request, window, cx);
        let id = request.id.clone();
        self.data.requests.push(request);
        self.open(Main::Request(id), window, cx);
        self.editor.update(cx, |e, cx| e.focus_url(window, cx));
        self.check_onboarding(window, cx);
    }

    /// Replaces the open request's method, URL, headers, body and auth with a
    /// pasted cURL command's, keeping its name and place, with an Undo.
    fn apply_curl(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let parsed = reqlo_core::curl::parse(text);
        if parsed.url.is_empty() || !matches!(self.main, Main::Request(_)) {
            return;
        }
        let before = self.editor.update(cx, |e, cx| e.collect(cx));
        let after = ApiRequest {
            method: parsed.method,
            url: parsed.url,
            headers: parsed.headers,
            query_params: parsed.query_params,
            body: parsed.body,
            body_type: parsed.body_type,
            body_drafts: parsed.body_drafts,
            auth: parsed.auth,
            updated_at: reqlo_core::now_ms(),
            ..before.clone()
        };
        let drafts = &after.body_drafts;
        let files = drafts
            .form_data
            .iter()
            .flat_map(|r| &r.files)
            .chain(&drafts.binary.file)
            .filter(|f| reqlo_core::file::problem(f).is_some())
            .count();
        self.replace_request(after, window, cx);

        let mut message = t!("notice.curl_replaced").into_owned().to_string();
        if files > 0 {
            message.push(' ');
            message.push_str(&plural("notice.curl_files", files));
        }
        let this = cx.entity().downgrade();
        let note = Notification::info(message).action(move |_, _, cx| {
            let this = this.clone();
            let before = before.clone();
            Button::new("undo-curl").small().label(t!("common.undo").into_owned()).on_click(cx.listener(
                move |note, _, window, cx| {
                    let before = before.clone();
                    let _ = this.update(cx, |this, cx| this.replace_request(before, window, cx));
                    note.dismiss(window, cx);
                },
            ))
        });
        window.push_notification(note, cx);
    }

    /// Saves a new version of a request and shows it if it's open.
    fn replace_request(&mut self, request: ApiRequest, window: &mut Window, cx: &mut Context<Self>) {
        self.persist(&request, window, cx);
        let Some(slot) = self.data.requests.iter_mut().find(|r| r.id == request.id) else { return };
        let id = request.id.clone();
        *slot = request;
        if self.main == Main::Request(id.clone()) {
            self.open(Main::Request(id), window, cx);
        }
        cx.notify();
    }

    fn code_parts(&mut self, cx: &mut Context<Self>) -> resolve::Parts {
        let request = self.editor.update(cx, |e, cx| e.collect(cx));
        let ancestors = self.ancestors_of(&request);
        let vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
        resolve::resolve_parts(&request, &ancestors, &vars, reqlo_core::now_ms())
    }

    /// Copies the open request as code, in the language last picked in the
    /// Code dialog.
    pub(super) fn copy_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lang = self.code_lang.get();
        let text = reqlo_core::snippet::generate(lang, &self.code_parts(cx));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(Notification::info(t!("notice.copied_as", lang = lang.label()).into_owned()), cx);
    }

    pub(super) fn show_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parts = self.code_parts(cx);
        let remembered = self.code_lang.clone();
        let view = cx.new(|cx| CodeView::new(parts, remembered, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(t!("workbench.code").into_owned()).w(px(760.)).child(view.clone())
        });
    }

    fn open_curl_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| CurlImport::new(window, cx));
        let this = cx.entity().downgrade();
        let ok = form.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let form = ok.clone();
            let this = this.clone();
            dialog
                .title(t!("notice.import_curl").into_owned())
                .w(px(640.))
                .child(ok.clone())
                .footer(
                    DialogFooter::new()
                        .child(
                            DialogClose::new().trigger(|b| b.outline().small().label(t!("common.cancel").into_owned())),
                        )
                        .child(DialogAction::new().child(
                            Button::new("import-curl").primary().small().label(t!("common.import").into_owned()),
                        )),
                )
                .on_ok(move |_, window, cx| {
                    let Some(request) = form.read(cx).parsed(cx) else { return false };
                    this.update(cx, |this, cx| this.import_curl(request, window, cx)).is_ok()
                })
        });
        form.update(cx, |f, cx| f.focus(window, cx));
    }

    /// Adds an imported request next to the open one, or to Drafts.
    fn import_curl(&mut self, parsed: ApiRequest, window: &mut Window, cx: &mut Context<Self>) {
        let (collection, folder) = match &self.main {
            Main::Request(id) => self.request(id).map(|r| (r.collection_id.clone(), r.folder_id.clone())),
            _ => None,
        }
        .unwrap_or_default();
        let siblings = self.data.requests.iter().filter(|r| r.collection_id == collection && r.folder_id == folder);
        let request = ApiRequest {
            workspace_id: self.data.workspace.id.clone(),
            position: Self::next_position(siblings.map(|r| &r.position)),
            collection_id: collection,
            folder_id: folder,
            ..parsed
        };
        self.persist(&request, window, cx);
        let id = request.id.clone();
        self.data.requests.push(request);
        self.open(Main::Request(id), window, cx);
    }

    fn new_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let collection = Collection {
            workspace_id: self.data.workspace.id.clone(),
            position: Self::next_position(self.data.collections.iter().map(|c| &c.position)),
            ..Collection::default()
        };
        self.persist(&collection, window, cx);
        let id = collection.id.clone();
        self.data.collections.push(collection);
        self.open(Main::Collection(id), window, cx);
    }

    fn new_folder(&mut self, collection: String, parent: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let siblings =
            self.data.folders.iter().filter(|f| f.collection_id == collection && f.parent_folder_id == parent);
        let folder = Folder {
            workspace_id: self.data.workspace.id.clone(),
            position: Self::next_position(siblings.map(|f| &f.position)),
            collection_id: collection.clone(),
            parent_folder_id: parent.clone(),
            ..Folder::default()
        };
        self.collapsed.remove(&collection);
        if let Some(p) = parent {
            self.collapsed.remove(&p);
        }
        self.persist(&folder, window, cx);
        let id = folder.id.clone();
        self.data.folders.push(folder);
        // Opened with "New folder" selected, to be typed over.
        self.rename(Main::Folder(id), window, cx);
    }

    fn delete(&mut self, target: Main, window: &mut Window, cx: &mut Context<Self>) {
        let key = target_key(&target);
        if self.confirm_delete.as_deref() != Some(key.as_str()) {
            self.confirm_delete = Some(key);
            cx.notify();
            return;
        }
        self.confirm_delete = None;
        let tab_ix = self.open_tab_index();
        let result = match &target {
            Main::Request(id) => self.store.delete::<ApiRequest>(id),
            Main::Collection(id) => self.store.delete_collection(&self.data, id),
            Main::Folder(id) => self.store.delete_folder(&self.data, id),
            Main::Environment(id) => self.store.delete::<Environment>(id),
            Main::Globals | Main::History | Main::Runner | Main::Empty => Ok(()),
        };
        if let Err(e) = result {
            return self.notify_error(t!("notice.delete_failed", error = e).into_owned(), window, cx);
        }
        self.after_delete(tab_ix, window, cx);
    }

    /// Where the open request's tab is, to show a neighbour if it goes.
    fn open_tab_index(&self) -> Option<usize> {
        match &self.main {
            Main::Request(id) => self.tabs.iter().position(|t| t == id),
            _ => None,
        }
    }

    /// Catches up with a delete: closes what went, and shows a neighbour of
    /// the open request if it was one of them.
    fn after_delete(&mut self, tab_ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.reload(window, cx);
        // Connections of requests that are gone close with them.
        let orphans: Vec<String> =
            self.ws_console.read(cx).live().filter(|id| self.request(id).is_none()).map(str::to_owned).collect();
        self.ws_console.update(cx, |c, cx| orphans.iter().for_each(|id| c.disconnect(id, cx)));
        let still_open = match &self.main {
            Main::Request(id) => self.request(id).is_some(),
            Main::Collection(id) => self.data.collections.iter().any(|c| &c.id == id),
            Main::Folder(id) => self.data.folders.iter().any(|f| &f.id == id),
            Main::Environment(id) => self.data.environments.iter().any(|e| &e.id == id),
            _ => true,
        };
        if !still_open {
            let neighbour = tab_ix.and_then(|ix| self.tabs.get(ix.saturating_sub(1)).or(self.tabs.first()).cloned());
            match neighbour {
                Some(id) => self.open(Main::Request(id), window, cx),
                None => self.main = Main::Empty,
            }
        }
        cx.notify();
    }

    // ---- history ----

    fn refresh_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = match self.store.history(&self.data.workspace.id, HISTORY_LIMIT) {
            Ok(entries) => entries,
            Err(e) => {
                self.notify_error(t!("notice.history_load_failed", error = e).into_owned(), window, cx);
                Vec::new()
            }
        };
        self.history.update(cx, |h, cx| h.set_entries(entries, window, cx));
    }

    fn on_history_event(
        &mut self,
        _: &Entity<HistoryView>,
        event: &HistoryEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entry = |this: &Self, id: &str| this.store.get::<HistoryEntry>(id).ok().flatten();
        let result = match event {
            HistoryEvent::Open(id) => {
                let Some(entry) = entry(self, id) else { return };
                match entry.request_id.clone().filter(|rid| self.request(rid).is_some()) {
                    Some(rid) => {
                        // Show what that run got back, unless it was sent again since.
                        if self.in_flight.as_ref().is_none_or(|(id, _)| id != &rid) {
                            self.responses.insert(rid.clone(), saved_response(&entry));
                        }
                        self.open(Main::Request(rid), window, cx)
                    }
                    None => {
                        self.restore(&entry, window, cx);
                        window.push_notification(Notification::info(t!("notice.restored_draft").into_owned()), cx);
                    }
                }
                return;
            }
            HistoryEvent::Restore(id) => {
                if let Some(entry) = entry(self, id) {
                    self.restore(&entry, window, cx);
                }
                return;
            }
            HistoryEvent::TogglePin(id) => match entry(self, id) {
                Some(mut entry) => {
                    entry.pinned = !entry.pinned;
                    self.store.put(&entry)
                }
                None => Ok(()),
            },
            HistoryEvent::Delete(id) => self.store.delete::<HistoryEntry>(id),
            HistoryEvent::Clear => self.store.clear_history(&self.data.workspace.id),
            HistoryEvent::ExportHar => return self.export_history_har(window, cx),
        };
        if let Err(e) = result {
            self.notify_error(t!("notice.history_update_failed", error = e).into_owned(), window, cx);
        }
        self.refresh_history(window, cx);
    }

    /// Every kept execution as HAR, with secrets left out as other exports do.
    fn export_history_har(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries = match self.store.history(&self.data.workspace.id, HISTORY_LIMIT) {
            Ok(entries) => entries,
            Err(e) => return self.notify_error(t!("notice.history_load_failed", error = e).into_owned(), window, cx),
        };
        if entries.is_empty() {
            return window.push_notification(Notification::info(t!("notice.no_history").into_owned()), cx);
        }
        let mut redactor = redact::Redactor::default();
        entries.iter_mut().for_each(|h| redactor.history(h));
        let log = reqlo_core::har_export::build(&entries, env!("CARGO_PKG_VERSION"));
        let day = reqlo_core::har_export::iso_time(reqlo_core::model::now_ms());
        let name = format!("reqlo-history-{}.har", &day[..10]);
        self.save_export(
            name,
            serde_json::to_string_pretty(&log).map_err(|e| e.to_string()),
            redact::summary(redactor.left_out),
            window,
            cx,
        );
    }

    /// A new draft with the request exactly as the entry sent it.
    fn restore(&mut self, entry: &HistoryEntry, window: &mut Window, cx: &mut Context<Self>) {
        let snap = &entry.snapshot;
        let drafts = self.data.requests.iter().filter(|r| r.collection_id.is_none());
        let request = ApiRequest {
            workspace_id: self.data.workspace.id.clone(),
            position: Self::next_position(drafts.map(|r| &r.position)),
            name: snap.request_name.clone(),
            method: snap.method,
            url: snap.url.clone(),
            headers: snap.headers.clone(),
            query_params: snap.query_params.clone(),
            body: snap.body.clone(),
            body_type: snap.body_type,
            body_drafts: snap.body_drafts.clone(),
            auth: snap.auth.clone(),
            ..ApiRequest::default()
        };
        self.persist(&request, window, cx);
        let id = request.id.clone();
        self.data.requests.push(request);
        self.open(Main::Request(id), window, cx);
    }

    // ---- import / export ----

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Never the real dialog while driven: the portal would open on the desktop.
        let paths = crate::files::pick(false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(paths) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.import_file(&path, window, cx));
        })
        .detach();
    }

    /// Imports files (or folders) dragged in from the desktop, each the way
    /// Import would.
    fn import_dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        for path in paths.paths() {
            if path.is_dir() {
                self.import_dir(path, window, cx);
            } else {
                self.import_file(path, window, cx);
            }
        }
    }

    fn import_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = crate::files::pick_folder(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(paths) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.import_dir(&path, window, cx));
        })
        .detach();
    }

    /// A folder exported as one file per request (maybe edited in its Git
    /// repo since): the collection with the same id takes its state.
    fn sync_git_folder(&mut self, files: &[(String, String)], window: &mut Window, cx: &mut Context<Self>) {
        let (export, warnings) = match reqlo_core::git_export::read(files) {
            Ok(read) => read,
            Err(e) => return self.notify_error(e, window, cx),
        };
        let name = export.collection.name.clone();
        let synced = match self.store.sync_collection(&self.data, export) {
            Ok(s) => s,
            Err(e) => return self.notify_error(t!("import.failed", error = e).into_owned(), window, cx),
        };
        self.reload(window, cx);
        // The open page shows what the files said, or nothing if they dropped it.
        let main = match &self.main {
            Main::Request(id) if self.request(id).is_none() => Main::Empty,
            Main::Folder(id) if !self.data.folders.iter().any(|f| &f.id == id) => Main::Empty,
            other => other.clone(),
        };
        self.open(main, window, cx);
        let message = if synced.new_collection {
            t!("import.git_new", name = name, count = plural("count.requests", synced.added)).into_owned()
        } else if synced.added + synced.updated + synced.removed == 0 {
            t!("import.git_same", name = name).into_owned()
        } else {
            t!(
                "import.git_synced",
                name = name,
                added = synced.added,
                updated = synced.updated,
                removed = synced.removed
            )
            .into_owned()
        };
        window.push_notification(Notification::success(message), cx);
        if !warnings.is_empty() {
            notify_warnings(&warnings, window, cx);
        }
    }

    /// A Bruno collection folder, or a folder Reqlo exported for Git.
    fn import_dir(&mut self, dir: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        if dir.is_file() {
            return self.import_file(dir, window, cx);
        }
        let mut files = reqlo_core::git_sync::folder_files(dir);
        if reqlo_core::git_export::looks_like(&files) {
            return self.sync_git_folder(&files, window, cx);
        }
        if reqlo_core::postman_dump::looks_like(&files) {
            return self.import_postman_dump(reqlo_core::postman_dump::parse(&files), window, cx);
        }
        files.retain(|(p, _)| p.ends_with(".bru") || p == "bruno.json");
        if !files.iter().any(|(p, _)| p.ends_with(".bru")) {
            return self.notify_error(t!("import.not_bruno", path = dir.display()).into_owned(), window, cx);
        }
        let mut c = reqlo_core::bruno::parse_folder(&files);
        if let Export::Collection(col) = &mut c.export
            && col.collection.name.is_empty()
        {
            col.collection.name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            c.warnings.retain(|w| !w.contains("bruno.json"));
        }
        let imported = import::Imported {
            source: Source::Bruno,
            export: c.export,
            warnings: c.warnings,
            environments: c.environments,
        };
        self.finish_import(imported, window, cx);
    }

    fn import_file(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        // Postman's "Export data" comes as a zip.
        if let Ok(bytes) = std::fs::read(path)
            && bytes.starts_with(b"PK\x03\x04")
        {
            let files = match reqlo_core::postman_dump::unzip(&bytes) {
                Ok(files) => files,
                Err(e) => return self.notify_error(e, window, cx),
            };
            if !reqlo_core::postman_dump::looks_like(&files) {
                return self.notify_error(
                    t!("postman_dump.not_postman", path = path.display()).into_owned(),
                    window,
                    cx,
                );
            }
            return self.import_postman_dump(reqlo_core::postman_dump::parse(&files), window, cx);
        }
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                return self.notify_error(
                    t!("notice.read_failed", path = path.display(), error = e).into_owned(),
                    window,
                    cx,
                );
            }
        };
        if reqlo_core::sealed::is_sealed(&text) {
            return self.ask_import_password(path.to_path_buf(), text, window, cx);
        }
        self.import_text(path, text, window, cx);
    }

    /// Imports a file's text, already read (and opened, if it was sealed).
    fn import_text(&mut self, path: &std::path::Path, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(incoming) = env_files::Incoming::read(&file_name, &text) {
            return self.import_variables(None, &file_name, incoming, window, cx);
        }
        let mut imported = match import::parse(&text) {
            Ok(p) => p,
            Err(e) => return self.notify_error(e, window, cx),
        };
        // Remembered, to sync with the spec when it changes.
        if let (Source::OpenApi, Export::Collection(c)) = (imported.source, &mut imported.export) {
            let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            c.collection.spec_source = Some(path.display().to_string());
        }
        self.finish_import(imported, window, cx);
    }

    fn finish_import(&mut self, imported: import::Imported, window: &mut Window, cx: &mut Context<Self>) {
        let (what, is_workspace) = match (&imported.export, imported.source) {
            (Export::Workspace(w), _) => (t!("import.workspace", name = w.workspace.name).into_owned(), true),
            (Export::Collection(c), Source::Reqlo) => {
                (t!("import.collection", name = c.collection.name).into_owned(), false)
            }
            (Export::Collection(c), Source::Postman) => {
                (t!("import.postman", name = c.collection.name).into_owned(), false)
            }
            (Export::Collection(c), Source::Insomnia) => {
                (t!("import.insomnia", name = c.collection.name).into_owned(), false)
            }
            (Export::Collection(_), Source::Har) => (t!("import.har").into_owned(), false),
            (Export::Collection(c), Source::OpenApi) => {
                (t!("import.api", name = c.collection.name).into_owned(), false)
            }
            (Export::Collection(c), Source::Bruno) => {
                (t!("import.bruno", name = c.collection.name).into_owned(), false)
            }
            (Export::Collection(c), Source::Hoppscotch) => {
                (t!("import.hoppscotch", name = c.collection.name).into_owned(), false)
            }
            (Export::Collection(c), Source::Wsdl) => (t!("import.wsdl", name = c.collection.name).into_owned(), false),
        };
        let count = match &imported.export {
            Export::Collection(c) => format!(" ({})", plural("sidebar.found", c.requests.len())),
            Export::Workspace(_) => String::new(),
        };
        match self.store.import(imported.export, &self.data.workspace.id) {
            Ok(ws_id) => {
                let envs = imported.environments.len();
                for incoming in imported.environments {
                    // An environment of the same name takes the new variables.
                    let mut env =
                        self.data.environments.iter().find(|e| e.name == incoming.name).cloned().unwrap_or_else(|| {
                            Environment {
                                workspace_id: ws_id.clone(),
                                name: incoming.name.clone(),
                                ..Environment::default()
                            }
                        });
                    reqlo_core::model::merge_variables(&mut env.variables, &incoming.variables);
                    self.persist(&env, window, cx);
                }
                if is_workspace {
                    self.switch_workspace(&ws_id, window, cx);
                } else {
                    self.reload(window, cx);
                }
                let count = match envs {
                    0 => count,
                    n => format!("{count}{}", t!("import.with_envs", envs = plural("count.environments", n))),
                };
                window.push_notification(
                    Notification::success(t!("import.done", what = what, count = count).into_owned()),
                    cx,
                );
                if envs > 0 {
                    self.refresh_env_select(window, cx);
                }
                if !imported.warnings.is_empty() {
                    notify_warnings(&imported.warnings, window, cx);
                }
            }
            Err(e) => self.notify_error(t!("import.failed", error = e).into_owned(), window, cx),
        }
    }

    fn switch_workspace(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(Some(ws)) = self.store.get::<Workspace>(id) else { return };
        let _ = self.store.set_setting("activeWorkspace", Some(id));
        self.keep_cookies();
        // A run belongs to the workspace it started in.
        self.stop_run(None, cx);
        self.runner.update(cx, |r, cx| r.clear(cx));
        self.last_run_target = None;
        self.data.workspace = ws;
        self.load_cookies();
        self.active_env = self.store.setting(&format!("activeEnvironment:{id}")).ok().flatten();
        self.main = Main::Empty;
        self.restore_tabs();
        self.reload(window, cx);
    }

    /// The workspace without its secrets, in the clear.
    fn export_plain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut export = match self.store.export_workspace(&self.data.workspace.id) {
            Ok(Some(e)) => e,
            Ok(None) => return,
            Err(e) => return self.notify_error(t!("words.export_failed", error = e).into_owned(), window, cx),
        };
        let mut redactor = redact::Redactor::default();
        redactor.workspace_export(&mut export);
        let name = format!("{}.reqlo.json", slug(&self.data.workspace.name));
        let json = serde_json::to_string_pretty(&export).map_err(|e| e.to_string());
        self.save_export(name, json, redact::summary(redactor.left_out), window, cx);
    }

    pub(super) fn open_collection_export(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.data.collections.iter().find(|c| c.id == id).map(|c| c.name.clone()) else { return };
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            let (muted, border, hover) = (theme.muted_foreground, theme.border, theme.accent);
            let option = |format: ExportFormat, title: String, about: String| {
                let this = this.clone();
                let id = id.clone();
                v_flex()
                    .id(format.id())
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(div().text_sm().child(title))
                    .child(div().text_xs().text_color(muted).child(about))
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        let _ = this.update(cx, |this, cx| this.export_collection(&id, format, window, cx));
                    })
            };
            dialog.title(t!("export.title", name = name).into_owned()).w(px(460.)).child(
                v_flex()
                    .gap_2()
                    .child(option(ExportFormat::Reqlo, "Reqlo".into(), t!("export.reqlo").into_owned()))
                    .child(option(
                        ExportFormat::Postman,
                        "Postman Collection v2.1".into(),
                        t!("export.postman").into_owned(),
                    ))
                    .child(option(ExportFormat::OpenApi, "OpenAPI 3.1".into(), t!("export.openapi").into_owned()))
                    .child(option(ExportFormat::Git, t!("export.git").into_owned(), t!("export.git_hint").into_owned()))
                    .child(option(
                        ExportFormat::Html,
                        t!("export.html").into_owned(),
                        t!("export.html_hint").into_owned(),
                    ))
                    .child(div().text_xs().text_color(muted).child(t!("export.secrets_left_out").into_owned())),
            )
        });
    }

    fn export_collection(&mut self, id: &str, format: ExportFormat, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut export) = self.store.export_collection(&self.data, id) else { return };
        let mut redactor = redact::Redactor::default();
        redactor.collection_export(&mut export);
        let base = slug(&export.collection.name);
        if let ExportFormat::Git = format {
            let files = reqlo_core::git_export::files(&export);
            return self.save_folder(base, files, redact::summary(redactor.left_out), window, cx);
        }
        if let ExportFormat::Html = format {
            let html = reqlo_core::docs_html::build(&export);
            return self.save_export(format!("{base}.html"), Ok(html), redact::summary(redactor.left_out), window, cx);
        }
        let (name, json, warnings) = match format {
            ExportFormat::Reqlo => (format!("{base}.reqlo.json"), serde_json::to_string_pretty(&export), Vec::new()),
            ExportFormat::Postman => {
                let (doc, warnings) = reqlo_core::postman_export::build(&export);
                (format!("{base}.postman_collection.json"), serde_json::to_string_pretty(&doc), warnings)
            }
            ExportFormat::OpenApi => {
                let (doc, warnings) = reqlo_core::openapi_export::build(&export);
                (format!("{base}.openapi.json"), serde_json::to_string_pretty(&doc), warnings)
            }
            ExportFormat::Git | ExportFormat::Html => unreachable!("written above"),
        };
        if !warnings.is_empty() {
            notify_warnings(&warnings, window, cx);
        }
        self.save_export(name, json.map_err(|e| e.to_string()), redact::summary(redactor.left_out), window, cx);
    }

    /// Asks where to save, writes the file and says how it went.
    pub(super) fn save_export(
        &mut self,
        name: String,
        contents: Result<String, String>,
        note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let contents = match contents {
            Ok(c) => c,
            Err(e) => return self.notify_error(t!("words.export_failed", error = e).into_owned(), window, cx),
        };
        let dir = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let target = crate::files::save_path(&dir, &name, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = target.await else { return };
            let result = std::fs::write(&path, contents).map_err(|e| e.to_string());
            let _ = this.update_in(cx, |_, window, cx| match result {
                Ok(()) => {
                    let message = match &note {
                        Some(note) => format!("{} {note}", t!("export.done", path = path.display())),
                        None => t!("export.done", path = path.display()).into_owned(),
                    };
                    window.push_notification(Notification::success(message), cx)
                }
                Err(e) => {
                    window.push_notification(Notification::error(t!("words.export_failed", error = e).into_owned()), cx)
                }
            });
        })
        .detach();
    }

    /// Asks for a folder to create (or fill) and writes the files into it.
    fn save_folder(
        &mut self,
        name: String,
        files: Vec<reqlo_core::git_export::GitFile>,
        note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let target = crate::files::save_path(&dir, &name, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(root) = target.await else { return };
            let result = files.iter().try_for_each(|file| {
                let path = root.join(&file.path);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, &file.content)
            });
            let _ = this.update_in(cx, |_, window, cx| match result {
                Ok(()) => {
                    let mut message = t!("export.files_done", n = files.len(), path = root.display()).into_owned();
                    if let Some(note) = &note {
                        message = format!("{message} {note}");
                    }
                    window.push_notification(Notification::success(message), cx)
                }
                Err(e) => {
                    window.push_notification(Notification::error(t!("words.export_failed", error = e).into_owned()), cx)
                }
            });
        })
        .detach();
    }

    // ---- rendering ----

    fn row_actions(
        &self,
        section: &str,
        target: Main,
        add: Option<(Option<String>, Option<String>)>,
        folder_in: Option<(String, Option<String>)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = target_key(&target);
        let confirming = self.confirm_delete.as_deref() == Some(key.as_str());
        let group: SharedString = format!("{section}row-{key}").into();
        let favorite = match &target {
            Main::Request(id) => self.request(id).map(|r| r.favorite == Some(true)),
            _ => None,
        };
        let (rest, hover) = row_colors(self.main == target, cx);
        // Laid over the end of the label, on the row's own colour, so a row not
        // hovered shows its whole name.
        h_flex()
            .absolute()
            .right(px(4.))
            .top_0()
            .h_full()
            .items_center()
            .pl_1()
            .gap_0p5()
            .bg(rest)
            .when_some(favorite.filter(|_| !confirming), |el, on| {
                let target = target.clone();
                el.child(
                    Button::new(SharedString::from(format!("fav-{key}")))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(if on { Ph::StarFill } else { Ph::Star }))
                        .tooltip(if on { t!("sidebar.unfavorite") } else { t!("sidebar.favorite") }.into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if let Main::Request(id) = &target {
                                this.toggle_favorite(id, window, cx)
                            }
                        })),
                )
            })
            .when(confirming, |el| el.group_hover(group.clone(), |s| s.bg(hover)))
            .when(!confirming, |el| el.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.).bg(hover)))
            .when_some(add, |el, (collection, folder)| {
                el.child(
                    Button::new(SharedString::from(format!("add-{key}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip(t!("sidebar.new_request").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.new_request(collection.clone(), folder.clone(), window, cx)
                        })),
                )
            })
            .when_some(folder_in, |el, (collection, parent)| {
                el.child(
                    Button::new(SharedString::from(format!("folder-{key}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::FolderClosed)
                        .tooltip(t!("sidebar.new_folder").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.new_folder(collection.clone(), parent.clone(), window, cx)
                        })),
                )
            })
            .when(!confirming && matches!(target, Main::Collection(_) | Main::Folder(_)), |el| {
                let target = target.clone();
                el.child(
                    Button::new(SharedString::from(format!("run-{key}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Play)
                        .tooltip(t!("sidebar.run_all").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.start_run(target.clone(), window, cx)
                        })),
                )
            })
            .when_some(
                match &target {
                    Main::Collection(id) if !confirming => Some(id.clone()),
                    _ => None,
                },
                |el, id| {
                    el.child(
                        Button::new(SharedString::from(format!("export-{key}")))
                            .ghost()
                            .xsmall()
                            .icon(IconName::ArrowUp)
                            .tooltip(t!("sidebar.export_collection").into_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_collection_export(id.clone(), window, cx)
                            })),
                    )
                },
            )
            .when(!confirming && matches!(target, Main::Request(_) | Main::Collection(_)), |el| {
                let target = target.clone();
                el.child(
                    Button::new(SharedString::from(format!("dup-{key}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Copy)
                        .tooltip(t!("common.duplicate").into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.duplicate(target.clone(), window, cx)
                        })),
                )
            })
            .child(if confirming {
                Button::new(SharedString::from(format!("del-{key}")))
                    .danger()
                    .xsmall()
                    .label(t!("common.delete_confirm").into_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.delete(target.clone(), window, cx)
                    }))
            } else {
                Button::new(SharedString::from(format!("del-{key}")))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Delete)
                    .tooltip(t!("common.delete").into_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.delete(target.clone(), window, cx)
                    }))
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn tree_row(
        &self,
        section: &str,
        depth: usize,
        target: Main,
        label: AnyElement,
        leading: AnyElement,
        actions: AnyElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = target_key(&target);
        let selected = self.main == target || self.is_picked(&target);
        let cursor = self.tree_focused && self.tree_cursor.as_ref().is_some_and(|(s, m)| *s == section && *m == target);
        let ring = cx.theme().ring;
        // Rows outside the tree (favorites) neither move nor take drops.
        let in_tree = section.is_empty();
        let drag = self.tree_drag(&target).filter(|_| in_tree);
        let drop_on = tree::drop_on(&target).filter(|_| in_tree);
        let row_hover = row_colors(false, cx).1;
        let theme = cx.theme();
        let (drop_bg, drop_edge) = (theme.drop_target, theme.primary);
        let before = matches!(drop_on, Some(DropOn::Request(_)));
        let this = cx.entity().downgrade();
        h_flex()
            .id(SharedString::from(format!("{section}tree-{key}")))
            .group(SharedString::from(format!("{section}row-{key}")))
            .h(px(28.))
            .pl(px(8. + depth as f32 * 14.))
            .pr_1()
            .gap_1p5()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .relative()
            .when(selected, |el| el.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground))
            .when(!selected, |el| el.hover(|s| s.bg(row_hover)))
            .border_t_2()
            .border_color(gpui_kit::transparent_black())
            // Drawn over the row, so the cursor moves nothing in it.
            .when(cursor, |el| el.child(div().absolute().inset_0().rounded_md().border_1().border_color(ring)))
            .child(leading)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(actions)
            .when_some(drag, |row, drag| row.on_drag(drag, |d, grab, _, cx| cx.new(|_| d.grabbed_at(grab))))
            .when_some(drop_on, |row, on| {
                row.drag_over::<TreeDrag>(
                    move |style, _, _, _| {
                        if before { style.border_color(drop_edge) } else { style.bg(drop_bg) }
                    },
                )
                .on_drop(cx.listener(move |this, d: &TreeDrag, window, cx| this.drop_on(&d.item, &on, window, cx)))
            })
            .on_click(cx.listener({
                let target = target.clone();
                let section = tree::section(section);
                move |this, event: &ClickEvent, window, cx| {
                    match &target {
                        Main::Request(id) if this.pick_click(id, event.modifiers(), cx) => return,
                        Main::Request(_) => {}
                        _ => this.clear_picks(cx),
                    }
                    // A click puts the keys' cursor on the row, and the keys
                    // in the tree, so the arrows carry on from it.
                    this.tree_cursor = Some((section, target.clone()));
                    this.tree_focus.focus(window, cx);
                    if let Main::Collection(id) | Main::Folder(id) = &target {
                        // Clicking an open container folds it; any other click opens it.
                        if this.main == target {
                            if !this.collapsed.remove(id) {
                                this.collapsed.insert(id.clone());
                            }
                            cx.notify();
                            return;
                        }
                        this.collapsed.remove(id);
                    }
                    this.open(target.clone(), window, cx)
                }
            }))
            .context_menu(move |menu, _, cx| Self::row_menu(this.clone(), &target, menu, cx))
    }

    fn request_row(&self, section: &str, depth: usize, r: &ApiRequest, cx: &mut Context<Self>) -> AnyElement {
        let method = div()
            .w(px(44.))
            .flex_none()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(request_badge(r, cx).1)
            .child(request_badge(r, cx).0)
            .into_any_element();
        let label = if r.name.trim().is_empty() { t!("sidebar.untitled").into_owned() } else { r.name.clone() };
        let target = Main::Request(r.id.clone());
        let actions = self.row_actions(section, target.clone(), None, None, cx).into_any_element();
        self.tree_row(section, depth, target, label.into_any_element(), method, actions, cx).into_any_element()
    }

    fn folder_row(&self, depth: usize, f: &Folder, cx: &mut Context<Self>) -> AnyElement {
        let collection = &f.collection_id;
        let open = !self.collapsed.contains(&f.id);
        let icon = if open { IconName::FolderOpen } else { IconName::FolderClosed };
        let target = Main::Folder(f.id.clone());
        let actions = self
            .row_actions(
                "",
                target.clone(),
                Some((Some(collection.to_owned()), Some(f.id.clone()))),
                Some((collection.to_owned(), Some(f.id.clone()))),
                cx,
            )
            .into_any_element();
        let leading = div().text_color(cx.theme().muted_foreground).child(icon).into_any_element();
        self.tree_row("", depth, target, f.name.clone().into_any_element(), leading, actions, cx).into_any_element()
    }

    fn collection_row(&self, c: &Collection, cx: &mut Context<Self>) -> AnyElement {
        let open = !self.collapsed.contains(&c.id);
        let chevron = if open { IconName::ChevronDown } else { IconName::ChevronRight };
        let target = Main::Collection(c.id.clone());
        let actions = self
            .row_actions("", target.clone(), Some((Some(c.id.clone()), None)), Some((c.id.clone(), None)), cx)
            .into_any_element();
        let leading = div().text_color(cx.theme().muted_foreground).child(chevron).into_any_element();
        let label = div().font_weight(FontWeight::MEDIUM).child(c.name.clone()).into_any_element();
        self.tree_row("", 0, target, label, leading, actions, cx).into_any_element()
    }

    /// The sidebar's rows, in order, without building them: only the rows on
    /// screen become elements, so a collection of thousands stays quick.
    fn tree_items(&self, cx: &App) -> Vec<TreeItem> {
        let mut out = Vec::new();
        let requests = &self.data.requests;
        let query = self.search.read(cx).value().trim().to_lowercase();
        if !query.is_empty() {
            let found: Vec<usize> = (0..requests.len())
                .filter(|&i| {
                    requests[i].name.to_lowercase().contains(&query) || requests[i].url.to_lowercase().contains(&query)
                })
                .collect();
            out.push(TreeItem::Heading(match found.len() {
                0 => t!("sidebar.no_match").into_owned().into(),
                n => plural("sidebar.found", n).into(),
            }));
            out.extend(found.into_iter().map(|index| TreeItem::Request { section: "found-", depth: 0, index }));
            return out;
        }
        let favorites: Vec<usize> = (0..requests.len()).filter(|&i| requests[i].favorite == Some(true)).collect();
        if !favorites.is_empty() {
            out.push(TreeItem::Heading(t!("sidebar.favorites", n = favorites.len()).into_owned().into()));
            out.extend(favorites.into_iter().map(|index| TreeItem::Request { section: "fav-", depth: 0, index }));
        }
        // Group once, keeping the stored order inside each group.
        let mut groups = TreeGroups::default();
        for (i, f) in self.data.folders.iter().enumerate() {
            groups.folders.entry((f.collection_id.as_str(), f.parent_folder_id.as_deref())).or_default().push(i);
        }
        for (i, r) in requests.iter().enumerate() {
            groups.requests.entry((r.collection_id.as_deref(), r.folder_id.as_deref())).or_default().push(i);
        }
        for (index, c) in self.data.collections.iter().enumerate() {
            out.push(TreeItem::Collection { index });
            if !self.collapsed.contains(&c.id) {
                self.walk(&groups, 1, &c.id, None, &mut out);
            }
        }
        if requests.iter().any(|r| r.collection_id.is_none()) {
            out.push(TreeItem::Drafts);
            groups.push_requests(&mut out, 0, None, None);
        }
        out
    }

    /// Folders under `parent`, each followed by what is open inside it, then
    /// the requests directly under `parent`.
    fn walk<'a>(
        &'a self,
        groups: &TreeGroups<'a>,
        depth: usize,
        collection: &'a str,
        parent: Option<&'a str>,
        out: &mut Vec<TreeItem>,
    ) {
        for &index in groups.folders.get(&(collection, parent)).into_iter().flatten() {
            out.push(TreeItem::Folder { depth, index });
            let f = &self.data.folders[index];
            if !self.collapsed.contains(&f.id) {
                self.walk(groups, depth + 1, collection, Some(&f.id), out);
            }
        }
        groups.push_requests(out, depth, Some(collection), parent);
    }

    fn tree_item(&self, item: &TreeItem, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let heading = |text: SharedString| {
            div().size_full().flex().items_end().px_2().pb_1().text_xs().text_color(muted).child(text)
        };
        match *item {
            TreeItem::Heading(ref text) => heading(text.clone()).into_any_element(),
            TreeItem::Request { section, depth, index } => match self.data.requests.get(index) {
                Some(r) => self.request_row(section, depth, r, cx),
                None => div().into_any_element(),
            },
            TreeItem::Folder { depth, index } => match self.data.folders.get(index) {
                Some(f) => self.folder_row(depth, f, cx),
                None => div().into_any_element(),
            },
            TreeItem::Collection { index } => match self.data.collections.get(index) {
                Some(c) => self.collection_row(c, cx),
                None => div().into_any_element(),
            },
            TreeItem::Drafts => {
                let drop_bg = cx.theme().drop_target;
                heading(t!("sidebar.drafts").into_owned().into())
                    .id("tree-drafts")
                    .rounded_md()
                    .drag_over::<TreeDrag>(move |style, _, _, _| style.bg(drop_bg))
                    .on_drop(
                        cx.listener(|this, d: &TreeDrag, window, cx| {
                            this.drop_on(&d.item, &DropOn::Drafts, window, cx)
                        }),
                    )
                    .into_any_element()
            }
        }
    }

    /// Scrolls the tree while a drag holds the pointer near one of its edges,
    /// so a row can be carried to one that is off screen.
    fn autoscroll_tree(&mut self, cx: &mut Context<Self>) {
        if self.tree_autoscroll == px(0.) || self.tree_autoscroll_task.is_some() {
            return;
        }
        self.tree_autoscroll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let going = this.update(cx, |this, cx| {
                    let step = this.tree_autoscroll;
                    if step == px(0.) || !cx.has_active_drag() {
                        this.tree_autoscroll = px(0.);
                        this.tree_autoscroll_task = None;
                        return false;
                    }
                    let handle = this.tree_scroll.0.borrow().base_handle.clone();
                    let mut offset = handle.offset();
                    offset.y = (offset.y - step).clamp(-handle.max_offset().y, px(0.));
                    handle.set_offset(offset);
                    cx.notify();
                    true
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let pick_bar = self.render_pick_bar(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let env_id = self.active_env.clone();
        let items = Rc::new(self.tree_items(cx));
        let empty = items.is_empty();
        let tree = uniform_list(
            "tree",
            items.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range.map(|i| div().h(px(TREE_ROW)).pb_px().child(this.tree_item(&items[i], cx))).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.tree_scroll)
        .track_focus(&self.tree_focus)
        .key_context(keys::TREE_CONTEXT)
        .on_action(cx.listener(|this, _: &keys::TreeDown, _, cx| this.step_tree_cursor(1, cx)))
        .on_action(cx.listener(|this, _: &keys::TreeUp, _, cx| this.step_tree_cursor(-1, cx)))
        .on_action(cx.listener(|this, _: &keys::TreeExpand, _, cx| this.expand_tree_cursor(cx)))
        .on_action(cx.listener(|this, _: &keys::TreeCollapse, _, cx| this.collapse_tree_cursor(cx)))
        .on_action(cx.listener(|this, _: &keys::TreeOpen, window, cx| this.open_tree_cursor(window, cx)))
        .on_action(cx.listener(|this, _: &keys::TreeClearPicks, _, cx| this.clear_picks(cx)))
        .on_drag_move::<TreeDrag>(cx.listener(|this, e: &DragMoveEvent<TreeDrag>, _, cx| {
            this.tree_autoscroll = edge_scroll(e.event.position, e.bounds);
            this.autoscroll_tree(cx);
        }))
        .flex_1()
        .min_h_0()
        .p_2();
        let onboarding = self.render_onboarding(cx);
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .child(
                h_flex()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .justify_between()
                    .child(
                        div()
                            .id("workspace-name")
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .child(self.data.workspace.name.clone())
                            .on_click(cx.listener(|this, _, window, cx| this.open(Main::Globals, window, cx))),
                    )
                    .child(
                        h_flex()
                            .gap_0p5()
                            .child(
                                Button::new("import")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowDown)
                                    .tooltip(t!("sidebar.import_hint").into_owned())
                                    .dropdown_menu({
                                        let this = cx.entity().downgrade();
                                        move |menu, _, _| {
                                            let (a, b, c) = (this.clone(), this.clone(), this.clone());
                                            menu.item(
                                                PopupMenuItem::new(t!("sidebar.import_file").into_owned()).on_click(
                                                    move |_, window, cx| {
                                                        let _ = a.update(cx, |this, cx| this.import(window, cx));
                                                    },
                                                ),
                                            )
                                            .item(
                                                PopupMenuItem::new(t!("sidebar.import_folder").into_owned()).on_click(
                                                    move |_, window, cx| {
                                                        let _ = b.update(cx, |this, cx| this.import_folder(window, cx));
                                                    },
                                                ),
                                            )
                                            .item(
                                                PopupMenuItem::new(t!("record.start").into_owned()).on_click(
                                                    move |_, window, cx| {
                                                        let _ =
                                                            c.update(cx, |this, cx| this.start_recording(window, cx));
                                                    },
                                                ),
                                            )
                                        }
                                    }),
                            )
                            .child(
                                Button::new("import-curl-open")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::SquareTerminal)
                                    .tooltip(t!("sidebar.import_curl").into_owned())
                                    .on_click(cx.listener(|this, _, window, cx| this.open_curl_import(window, cx))),
                            )
                            .child(
                                Button::new("export")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowUp)
                                    .tooltip(t!("sidebar.export_workspace").into_owned())
                                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .px_2()
                    .gap_1()
                    .child(div().flex_1().child(Select::new(&self.env_select).small().id("environment")))
                    .child(
                        Button::new("edit-env")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .tooltip(
                                if env_id.is_some() {
                                    t!("sidebar.edit_environment")
                                } else {
                                    t!("sidebar.new_environment")
                                }
                                .into_owned(),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| match &env_id {
                                Some(id) => this.open(Main::Environment(id.clone()), window, cx),
                                None => this.add_environment(window, cx),
                            })),
                    ),
            )
            .child(
                h_flex()
                    .px_2()
                    .pt_2()
                    .gap_1()
                    .child(
                        Button::new("new-request")
                            .small()
                            .flex_1()
                            .icon(IconName::Plus)
                            .label(t!("sidebar.request").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.new_request(None, None, window, cx))),
                    )
                    .child(
                        Button::new("new-collection")
                            .small()
                            .flex_1()
                            .icon(IconName::Plus)
                            .label(t!("sidebar.collection").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.new_collection(window, cx))),
                    ),
            )
            .child(
                div().px_2().pt_2().child(
                    Input::new(&self.search)
                        .small()
                        .id("sidebar-search")
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
            .children(onboarding)
            .children(pick_bar)
            .child(if empty {
                div()
                    .flex_1()
                    .p_5()
                    .text_sm()
                    .text_color(muted)
                    .child(t!("sidebar.empty").into_owned())
                    .into_any_element()
            } else {
                tree.into_any_element()
            })
            .child(
                h_flex()
                    // A narrow sidebar, or Runner joining, would push the last ones out of sight.
                    .flex_wrap()
                    .border_t_1()
                    .border_color(theme.sidebar_border)
                    .px_2()
                    .py_1()
                    .gap_1()
                    .child(
                        Button::new("open-history")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Inbox)
                            .label(t!("sidebar.history").into_owned())
                            .when(self.main == Main::History, |b| b.selected(true))
                            .on_click(cx.listener(|this, _, window, cx| this.open(Main::History, window, cx))),
                    )
                    .when(self.runner.read(cx).has_run(), |el| {
                        el.child(
                            Button::new("open-runner")
                                .ghost()
                                .xsmall()
                                .label(t!("sidebar.runner").into_owned())
                                .when(self.main == Main::Runner, |b| b.selected(true))
                                .on_click(cx.listener(|this, _, window, cx| this.open(Main::Runner, window, cx))),
                        )
                    })
                    .children(self.mock_button(cx))
                    .children(self.recording_button(cx))
                    .children(self.throttle_button(cx))
                    .child(
                        Button::new("globals")
                            .ghost()
                            .xsmall()
                            .label(t!("sidebar.globals").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.open(Main::Globals, window, cx))),
                    )
                    .child(
                        Button::new("open-cookies")
                            .ghost()
                            .xsmall()
                            .label(t!("sidebar.cookies").into_owned())
                            .tooltip(t!("sidebar.cookies_hint").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.show_cookies(window, cx))),
                    )
                    .child(
                        Button::new("add-env")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .label(t!("sidebar.env").into_owned())
                            .tooltip(t!("sidebar.new_environment").into_owned())
                            .on_click(cx.listener(|this, _, window, cx| this.add_environment(window, cx))),
                    )
                    // Settings and shortcuts keep together, at the right of whichever line they land on.
                    .child(
                        h_flex()
                            .ml_auto()
                            .gap_1()
                            .child(
                                Button::new("open-settings")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Settings)
                                    .tooltip(t!("sidebar.settings").into_owned())
                                    .on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx))),
                            )
                            .child(
                                Button::new("show-shortcuts")
                                    .ghost()
                                    .xsmall()
                                    .label("?")
                                    .tooltip(t!("sidebar.shortcuts").into_owned())
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(keys::ShowShortcuts), cx)
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut env_files = match &self.main {
            Main::Environment(id) => {
                Some((self.env_import_button(id, cx), self.env_export_button(id, cx), self.env_compare_button(id, cx)))
            }
            _ => None,
        };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (heading, hint, container) = match &self.main {
            Main::Collection(_) => (t!("page.collection"), t!("page.collection_hint"), true),
            Main::Folder(_) => (t!("page.folder"), t!("page.folder_hint"), true),
            Main::Environment(_) => (t!("page.environment"), t!("page.environment_hint"), false),
            _ => (t!("page.workspace"), t!("page.globals_hint"), false),
        };
        let (heading, hint) = (heading.into_owned(), hint.into_owned());
        let section = |title: Cow<'static, str>| {
            div().pt_4().pb_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(title.into_owned())
        };
        let target = self.main.clone();
        let deletable = matches!(target, Main::Collection(_) | Main::Folder(_) | Main::Environment(_));
        let git = matches!(target, Main::Collection(_)) && self.git_panel.read(cx).dir().is_some();
        v_flex()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .child(div().text_xs().text_color(muted).child(heading))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().max_w(px(420.)).child(Input::new(&self.title).id("settings-name")))
                    .when(container, |el| {
                        let target = target.clone();
                        el.child(
                            Button::new("settings-run")
                                .small()
                                .icon(IconName::Play)
                                .label(t!("common.run").into_owned())
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.start_run(target.clone(), window, cx)),
                                ),
                        )
                    })
                    .when_some(self.git_sync_of(&target), |el, (id, dir)| {
                        el.child(match dir {
                            None => Button::new("settings-git-sync")
                                .small()
                                .icon(IconName::Folder)
                                .label(t!("git_sync.button").into_owned())
                                .tooltip(t!("git_sync.hint").into_owned())
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.choose_git_sync(&id, window, cx)),
                                ),
                            Some(dir) => Button::new("settings-git-sync")
                                .small()
                                .icon(IconName::Folder)
                                .label(t!("git_sync.stop").into_owned())
                                .tooltip(t!("git_sync.syncing", path = dir).into_owned())
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.set_git_sync(&id, None, window, cx)),
                                ),
                        })
                    })
                    .when_some(self.spec_of(&target), |el, (id, path)| {
                        el.child(
                            Button::new("settings-spec-sync")
                                .small()
                                .icon(IconName::RefreshCw)
                                .label(t!("spec_sync.button").into_owned())
                                .tooltip(t!("spec_sync.hint", path = path).into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| this.sync_spec(&id, window, cx))),
                        )
                    })
                    .when(container, |el| {
                        let target = target.clone();
                        el.child(
                            Button::new("settings-replace")
                                .small()
                                .icon(IconName::Search)
                                .label(t!("page.replace").into_owned())
                                .tooltip(t!("page.replace_hint").into_owned())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.show_replace(target.clone(), window, cx)
                                })),
                        )
                    })
                    .when_some(
                        match &target {
                            Main::Environment(id) => Some(id.clone()),
                            _ => None,
                        },
                        |el, id| {
                            let active = self.active_env.as_deref() == Some(id.as_str());
                            el.child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .text_xs()
                                    .when(active, |d| d.bg(theme.success.opacity(0.12)).text_color(theme.success))
                                    .when(!active, |d| d.bg(theme.muted).text_color(muted))
                                    .child(if active { t!("page.active") } else { t!("page.inactive") }.into_owned()),
                            )
                            .when_some(env_files.take(), |el, (import, export, compare)| {
                                el.child(import).child(export).child(compare)
                            })
                            .when(!active, |el| {
                                el.child(
                                    Button::new("settings-set-active")
                                        .small()
                                        .icon(IconName::Check)
                                        .label(t!("page.set_active").into_owned())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.set_active_env(Some(id.clone()), cx);
                                            this.refresh_env_select(window, cx);
                                        })),
                                )
                            })
                        },
                    )
                    .when(matches!(target, Main::Collection(_) | Main::Environment(_)), |el| {
                        let target = target.clone();
                        el.child(
                            Button::new("settings-duplicate")
                                .small()
                                .icon(IconName::Copy)
                                .label(t!("common.duplicate").into_owned())
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.duplicate(target.clone(), window, cx)),
                                ),
                        )
                    })
                    .when(deletable, |el| {
                        let key = target_key(&target);
                        let confirming = self.confirm_delete.as_deref() == Some(key.as_str());
                        el.child(
                            Button::new("settings-delete")
                                .small()
                                .when(confirming, |b| b.danger())
                                .label(
                                    if confirming { t!("common.delete_again") } else { t!("common.delete") }
                                        .into_owned(),
                                )
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.delete(target.clone(), window, cx)),
                                ),
                        )
                    }),
            )
            .child(div().pt_1().text_sm().text_color(muted).child(hint))
            .when(git, |el| el.child(section(t!("git.section"))).child(self.git_panel.clone()))
            .child(section(t!("page.variables")))
            .child(self.variables.clone())
            .when(container, |el| {
                el.child(section(t!("page.headers")))
                    .child(self.default_headers.clone())
                    .child(section(t!("page.auth")))
                    .child(self.default_auth.clone())
                    .child(section(t!("page.docs")))
                    .child(self.docs.clone())
            })
            .when(!container, |el| el.child(section(t!("page.preview"))).child(self.render_request_preview(cx)))
            .into_any_element()
    }
}

fn target_key(target: &Main) -> String {
    match target {
        Main::Request(id) | Main::Collection(id) | Main::Folder(id) | Main::Environment(id) => id.clone(),
        Main::Globals => "globals".into(),
        Main::History => "history".into(),
        Main::Runner => "runner".into(),
        Main::Empty => String::new(),
    }
}

/// What didn't come across in an import or export, at most four lines.
/// A token endpoint's answer as a token, keeping a refresh token the
/// provider didn't repeat.
pub(crate) fn read_token(
    response: &Response,
    environment: Option<&str>,
    previous: Option<&OAuth2CachedToken>,
) -> Result<OAuth2CachedToken, String> {
    if let Some(error) = &response.error {
        return Err(format!("Couldn't reach the token endpoint: {error}"));
    }
    let token = oauth2::parse_token(response.status, &response.body, reqlo_core::now_ms(), environment)?;
    Ok(match previous {
        Some(old) => oauth2::keep_refresh_token(token, old),
        None => token,
    })
}

/// What the pre-request script sees: the request as it would go out
/// without it.
pub(crate) fn pre_script_context(
    request: &ApiRequest,
    ancestors: &Ancestors,
    vars: &reqlo_core::template::VarMap,
) -> Result<script::RequestContext, String> {
    let prepared = resolve::prepare_with(request, ancestors, vars, reqlo_core::now_ms()).map_err(|e| e.to_string())?;
    let text_body = matches!(
        request.body_type,
        BodyType::Json | BodyType::Xml | BodyType::Raw | BodyType::UrlEncoded | BodyType::Graphql
    );
    Ok(script::RequestContext {
        method: prepared.method.as_str().to_owned(),
        url: prepared.url.clone(),
        headers: prepared.headers.iter().cloned().collect(),
        body: prepared.body.clone().filter(|_| text_body).and_then(|b| String::from_utf8(b).ok()),
        environment: vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
    })
}

/// What the post-response script sees.
pub(crate) fn post_script_context(
    prepared: &resolve::Prepared,
    vars: &reqlo_core::template::VarMap,
    response: &Response,
) -> (script::RequestContext, script::ResponseContext) {
    let request = script::RequestContext {
        method: prepared.method.as_str().to_owned(),
        url: prepared.url.clone(),
        headers: prepared.headers.iter().cloned().collect(),
        body: None,
        environment: vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
    };
    let received = script::ResponseContext {
        status: (response.error.is_none() && response.status > 0).then_some(response.status),
        status_text: response.status_text.clone(),
        ok: response.is_ok(),
        duration_ms: response.duration.as_millis() as u64,
        headers: response.headers.iter().cloned().collect(),
        body: String::from_utf8_lossy(&response.body).into_owned(),
    };
    (request, received)
}

/// A token request to make before sending, because the one the request
/// uses has expired.
pub(crate) struct TokenRenewal {
    /// Where the auth that holds the token lives.
    pub(crate) owner: Main,
    pub(crate) token_url: String,
    pub(crate) form: oauth2::Form,
    pub(crate) previous: Option<OAuth2CachedToken>,
}

/// Whether the request's OAuth token must be renewed first, and how; an
/// error when it can't be.
pub(crate) fn token_renewal(
    request: &ApiRequest,
    ancestors: &Ancestors,
    vars: &reqlo_core::template::VarMap,
) -> Result<Option<TokenRenewal>, String> {
    let (auth, _) = inherit::resolve_auth(&request.auth, ancestors);
    let Some(config) = auth.oauth2.filter(|_| auth.kind == AuthType::Oauth2) else { return Ok(None) };
    let owner = match inherit::auth_owner(&request.auth, ancestors) {
        Some(inherit::AuthOwner::Request) => Main::Request(request.id.clone()),
        Some(inherit::AuthOwner::Folder(id)) => Main::Folder(id),
        Some(inherit::AuthOwner::Collection(id)) => Main::Collection(id),
        None => return Ok(None),
    };
    match oauth2::renewal(&config, vars, reqlo_core::now_ms()) {
        Ok(Renewal::None) => Ok(None),
        Ok(Renewal::Fetch { token_url, form }) => {
            Ok(Some(TokenRenewal { owner, token_url, form, previous: config.cached_token.clone() }))
        }
        Ok(Renewal::SignInAgain) => Err("The OAuth 2.0 token has expired and the provider gave no refresh token. \
                                         Get a new access token in the Auth tab."
            .into()),
        Err(e) => Err(format!("Couldn't renew the expired OAuth 2.0 token: {e}")),
    }
}

/// Opens a page in the user's browser. `REQLO_OPEN_URL` names a program to
/// hand it to instead, so headless runs never reach a real browser.
pub(crate) fn open_in_browser(url: &str, cx: &mut App) {
    match std::env::var("REQLO_OPEN_URL") {
        Ok(program) if !program.is_empty() => {
            let _ = std::process::Command::new(program).arg(url).spawn();
        }
        _ => cx.open_url(url),
    }
}

fn notify_warnings(warnings: &[String], window: &mut Window, cx: &mut App) {
    let mut lines: Vec<String> = warnings.iter().take(4).cloned().collect();
    if warnings.len() > 4 {
        lines.push(t!("notice.and_more", n = warnings.len() - 4).into_owned());
    }
    window.push_notification(
        Notification::warning(lines.join("\n")).title(t!("notice.not_all").into_owned()).autohide(false),
        cx,
    );
}

#[derive(Clone, Copy)]
enum ExportFormat {
    Reqlo,
    Postman,
    OpenApi,
    Git,
    Html,
}

impl ExportFormat {
    fn id(self) -> &'static str {
        match self {
            Self::Reqlo => "export-reqlo",
            Self::Postman => "export-postman",
            Self::OpenApi => "export-openapi",
            Self::Git => "export-git",
            Self::Html => "export-html",
        }
    }
}

fn slug(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "workspace".into() } else { s }
}

pub(crate) fn history_entry(
    request: &ApiRequest,
    prepared: &reqlo_core::Prepared,
    response: &Response,
    workspace_id: &str,
    env: Option<(String, String)>,
) -> HistoryEntry {
    const KEEP: usize = 256 * 1024;
    let body = String::from_utf8_lossy(&response.body[..response.body.len().min(KEEP)]).into_owned();
    // What came out of a password manager stays out of History.
    let mask = reqlo_core::secret_ref::mask;
    let (resolved_url, body) = (mask(&prepared.url), mask(&body));
    HistoryEntry {
        id: new_id(),
        workspace_id: workspace_id.to_owned(),
        request_id: Some(request.id.clone()),
        request_name: request.name.clone(),
        method: request.method,
        url: request.url.clone(),
        resolved_url: Some(resolved_url.clone()),
        status: (response.status > 0).then_some(response.status),
        ok: response.is_ok(),
        duration_ms: response.duration.as_secs_f64() * 1000.0,
        size_bytes: response.size as u64,
        executed_at: now_ms(),
        environment_id: env.as_ref().map(|e| e.0.clone()),
        environment_name: env.map(|e| e.1),
        search_text: format!("{} {} {}", request.method.as_str(), request.name, resolved_url).to_lowercase(),
        snapshot: RequestSnapshot {
            request_id: Some(request.id.clone()),
            request_name: request.name.clone(),
            workspace_id: workspace_id.to_owned(),
            collection_id: request.collection_id.clone(),
            method: request.method,
            url: request.url.clone(),
            headers: request.headers.clone(),
            query_params: request.query_params.clone(),
            body: String::new(),
            body_type: request.body_type,
            body_drafts: request.body_drafts.clone(),
            auth: request.auth.clone(),
        },
        response_kind: if response.content_type().contains("json") { "json".into() } else { "text".into() },
        response_content_type: response.content_type().to_owned(),
        response_headers: response.headers.iter().cloned().collect(),
        response_body_truncated: response.body.len() > KEEP || response.truncated,
        response_body: body,
        error_message: response.error.as_deref().map(mask),
        ..HistoryEntry::default()
    }
}

/// Every sidebar row is this tall, with a pixel between rows, so the tree can
/// be a uniform list.
const TREE_ROW: f32 = 29.;
/// How many of a request's last sends its trend chart shows.
const TREND_SENDS: usize = 30;

/// How far a tick of edge scrolling moves the tree for a drag at `pointer`:
/// nothing in the middle, faster the nearer the pointer is to an edge (or past
/// it), negative toward the top. Nothing when the pointer is beside the tree.
fn edge_scroll(pointer: Point<Pixels>, bounds: Bounds<Pixels>) -> Pixels {
    const ZONE: f32 = 36.;
    const FASTEST: f32 = 18.;
    if pointer.x < bounds.left() || pointer.x > bounds.right() {
        return px(0.);
    }
    let into_top = f32::from(pointer.y - bounds.top());
    let into_bottom = f32::from(bounds.bottom() - pointer.y);
    let speed = |into: f32| FASTEST * ((ZONE - into) / ZONE).min(1.);
    if into_top < ZONE {
        px(-speed(into_top))
    } else if into_bottom < ZONE {
        px(speed(into_bottom))
    } else {
        px(0.)
    }
}

/// Folder and request indices by where they sit: (collection, parent folder).
#[derive(Default)]
struct TreeGroups<'a> {
    folders: HashMap<(&'a str, Option<&'a str>), Vec<usize>>,
    requests: HashMap<(Option<&'a str>, Option<&'a str>), Vec<usize>>,
}

impl TreeGroups<'_> {
    fn push_requests(&self, out: &mut Vec<TreeItem>, depth: usize, collection: Option<&str>, folder: Option<&str>) {
        for &index in self.requests.get(&(collection, folder)).into_iter().flatten() {
            out.push(TreeItem::Request { section: "", depth, index });
        }
    }
}

/// A sidebar row before it is built; see `Workbench::tree_items`.
enum TreeItem {
    Heading(SharedString),
    Collection { index: usize },
    Folder { depth: usize, index: usize },
    Request { section: &'static str, depth: usize, index: usize },
    Drafts,
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_mock();
        // gpui ignores hover after keyboard input until the mouse moves, and
        // files dragged in from another app bring no mouse move with them:
        // type in a field, then drag a file in, and nothing would take the
        // drop. Send the move the drag implies.
        if cx.has_active_drag() && window.last_input_was_keyboard() {
            window.defer(cx, |window, cx| {
                let position = window.mouse_position();
                let modifiers = window.modifiers();
                let event = MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers };
                window.dispatch_event(PlatformInput::MouseMove(event), cx);
            });
        }
        self.tree_focused = self.tree_focus.is_focused(window);
        let sidebar = self.render_sidebar(cx);
        let theme = cx.theme();
        let main: AnyElement = match &self.main {
            Main::Request(id) => {
                let ws = self.request(id).is_some_and(|r| r.protocol == Protocol::Websocket);
                let lower: AnyElement = if ws {
                    self.ws_console.clone().into_any_element()
                } else {
                    self.response.clone().into_any_element()
                };
                let lower = div().size_full().border_t_1().border_color(theme.border).child(lower);
                if self.request_collapsed {
                    v_flex()
                        .size_full()
                        .child(self.editor.clone())
                        .child(div().flex_1().min_h_0().child(lower))
                        .into_any_element()
                } else {
                    v_resizable("request-response")
                        .child(resizable_panel().size(px(360.)).child(self.editor.clone()))
                        .child(resizable_panel().child(lower))
                        .into_any_element()
                }
            }
            Main::Empty => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(theme.muted_foreground)
                .child(div().text_lg().child("Reqlo"))
                .child(div().text_sm().child(t!("notice.pick").into_owned()))
                .into_any_element(),
            Main::History => self.history.clone().into_any_element(),
            Main::Runner => self.runner.clone().into_any_element(),
            _ => self.render_settings(cx).into_any_element(),
        };
        let tabs = self.render_tabs(cx);
        let main = v_flex().size_full().children(tabs).child(div().flex_1().min_h_0().child(main));
        let drop_edge = cx.theme().primary;
        let root = self
            .on_actions(div().track_focus(&self.focus), cx)
            // Files dropped anywhere a field doesn't take them are imported.
            .border_2()
            .border_color(gpui::transparent_black())
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(drop_edge))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.import_dropped(paths, window, cx)));
        // Linux only draws it when the window is decorated by the app: a window
        // manager that decorates it already has its own.
        let title_bar = (!cfg!(target_os = "linux")
            || matches!(window.window_decorations(), Decorations::Client { .. }))
        .then(|| TitleBar::new().child(self.render_title(cx)));
        let theme = cx.theme();
        root.size_full().flex().flex_col().bg(theme.background).text_color(theme.foreground).children(title_bar).child(
            div().flex_1().min_h_0().child(
                h_resizable("workbench")
                    .child(
                        resizable_panel()
                            .size(px(280.))
                            .size_range(px(200.)..px(480.))
                            .visible(!self.sidebar_hidden)
                            .child(sidebar),
                    )
                    .child(resizable_panel().child(main)),
            ),
        )
    }
}

impl Workbench {
    /// The title bar's own area. On Linux it takes the presses itself: the
    /// bar would start moving the window at the first pixel of motion, and
    /// the compositor then swallows the second click of a double click, so
    /// maximizing by double click often missed.
    fn render_title(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = div()
            .id("title")
            .size_full()
            .flex()
            .items_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("Reqlo");
        if !cfg!(target_os = "linux") {
            return title;
        }
        title
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if e.click_count >= 2 {
                        this.title_press = None;
                        window.zoom_window();
                    } else {
                        this.title_press = Some(e.position);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, _| {
                let Some(from) = this.title_press else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    this.title_press = None;
                } else if (e.position.x - from.x).abs() > px(4.) || (e.position.y - from.y).abs() > px(4.) {
                    this.title_press = None;
                    window.start_window_move();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.title_press = None))
    }
}

/// A tree row's background at rest and under the pointer, as solid colours
/// so the hover actions can cover the end of the label.
fn row_colors(selected: bool, cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    if selected {
        let on = theme.sidebar.blend(theme.sidebar_accent);
        (on, on)
    } else {
        (theme.sidebar, theme.sidebar.blend(theme.sidebar_accent.opacity(0.5)))
    }
}
