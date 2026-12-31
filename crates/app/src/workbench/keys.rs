//! Keyboard shortcuts: the workbench's actions, their bindings, and the
//! dialog that lists them. `secondary` is Cmd on macOS and Ctrl elsewhere.

use rust_i18n::t;

use crate::_rust_i18n_translate;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, input::SelectAll, kbd::Kbd, v_flex};
use gpui_kit::{prelude::*, *};

use super::settings::Appearance;
use super::{Main, Workbench};

pub const CONTEXT: &str = "Workbench";
/// The sidebar tree, or another list that moves a selection with the
/// arrows (history), while it has the keys.
pub const TREE_CONTEXT: &str = "Tree";

// The sidebar tree's keys: move the cursor, fold and unfold, open.
actions!(reqlo, [TreeUp, TreeDown, TreeExpand, TreeCollapse, TreeOpen, TreeClearPicks]);

actions!(
    reqlo,
    [
        NewRequest,
        SendRequest,
        CloseTab,
        NextTab,
        PreviousTab,
        OpenHistory,
        NewEnvironment,
        ImportCurl,
        ImportFile,
        ImportFolder,
        ExportWorkspace,
        ShowShortcuts,
        OpenPalette,
        NewCollection,
        OpenGlobals,
        OpenCookies,
        OpenSettings,
        FindInResponse,
        DuplicateItem,
        RenameItem,
        DeleteItem,
        ShowCode,
        ToggleTheme,
        ToggleFavorite,
        SearchRequests,
        ToggleSidebar,
        RestoreWorkspace,
        ExportCollection,
        ToggleRequestPanel,
        CopyCode,
        SwitchEnvironment,
        SearchWorkspace,
        NewWindow,
        ZoomIn,
        ZoomOut,
        ZoomReset,
    ]
);

/// An action and what the shortcuts dialog calls it.
type Entry = (&'static dyn Action, &'static str);

/// What the shortcuts dialog lists, in groups.
const GROUPS: &[(&str, &[Entry])] = &[
    (
        "keys.group_requests",
        &[
            (&NewRequest, "keys.new_request"),
            (&SendRequest, "keys.send_request"),
            (&FindInResponse, "keys.find_in_response"),
            (&ShowCode, "keys.show_code"),
            (&DuplicateItem, "keys.duplicate_item"),
            (&RenameItem, "keys.rename_item"),
            (&ToggleFavorite, "keys.toggle_favorite"),
            (&SearchRequests, "keys.search_requests"),
            (&ToggleSidebar, "keys.toggle_sidebar"),
            (&RestoreWorkspace, "keys.restore_workspace"),
            (&ExportCollection, "keys.export_collection"),
            (&ToggleRequestPanel, "keys.toggle_request_panel"),
            (&CopyCode, "keys.copy_code"),
            (&SwitchEnvironment, "keys.switch_environment"),
            (&DeleteItem, "keys.delete_item"),
            (&CloseTab, "keys.close_tab"),
            (&NextTab, "keys.next_tab"),
            (&PreviousTab, "keys.previous_tab"),
        ],
    ),
    (
        "keys.group_navigation",
        &[
            (&OpenPalette, "keys.open_palette"),
            (&SearchWorkspace, "keys.search_workspace"),
            (&OpenHistory, "keys.open_history"),
            (&NewEnvironment, "keys.new_environment"),
            (&OpenSettings, "keys.open_settings"),
            (&ToggleTheme, "keys.toggle_theme"),
            (&NewWindow, "keys.new_window"),
            (&ZoomIn, "keys.zoom_in"),
            (&ZoomOut, "keys.zoom_out"),
            (&ZoomReset, "keys.zoom_reset"),
        ],
    ),
    (
        "keys.group_import_export",
        &[
            (&ImportCurl, "keys.import_curl"),
            (&ImportFile, "keys.import_file"),
            (&ImportFolder, "keys.import_folder"),
            (&ExportWorkspace, "keys.export_workspace"),
        ],
    ),
    ("keys.group_help", &[(&ShowShortcuts, "keys.show_shortcuts")]),
];

/// The keys of the sidebar tree and the history list: in the shortcuts
/// dialog, but not the palette, as they act on the list that has the keys.
const LIST_KEYS: &[Entry] = &[
    (&TreeUp, "keys.tree_up"),
    (&TreeDown, "keys.tree_down"),
    (&TreeExpand, "keys.tree_expand"),
    (&TreeCollapse, "keys.tree_collapse"),
    (&TreeOpen, "keys.tree_open"),
    (&TreeClearPicks, "keys.tree_clear_picks"),
];

/// Commands only the palette offers.
const UNBOUND: &[Entry] = &[
    (&NewCollection, "keys.new_collection"),
    (&OpenGlobals, "keys.open_globals"),
    (&OpenCookies, "keys.open_cookies"),
];

/// What the command palette lists under Commands.
pub(super) fn commands() -> Vec<(Box<dyn Action>, String)> {
    GROUPS
        .iter()
        .flat_map(|(_, items)| items.iter())
        .chain(UNBOUND)
        .filter(|(action, _)| !action.partial_eq(&OpenPalette))
        .map(|(action, key)| (action.boxed_clone(), _rust_i18n_translate(&rust_i18n::locale(), key).into_owned()))
        .collect()
}

pub fn init(cx: &mut App) {
    let context = KeyBindingContextPredicate::parse(CONTEXT).ok().map(std::rc::Rc::new);
    macro_rules! bind {
        ($keys:expr, $action:expr) => {
            KeyBinding::load($keys, Box::new($action), context.clone(), false, None, cx).expect("a valid key binding")
        };
    }
    let bindings = [
        bind!("secondary-t", NewRequest),
        bind!("secondary-enter", SendRequest),
        bind!("secondary-w", CloseTab),
        bind!("secondary-alt-right", NextTab),
        bind!("ctrl-tab", NextTab),
        bind!("secondary-alt-left", PreviousTab),
        bind!("ctrl-shift-tab", PreviousTab),
        bind!("secondary-shift-h", OpenHistory),
        bind!("secondary-shift-n", NewEnvironment),
        bind!("secondary-shift-i", ImportCurl),
        bind!("secondary-shift-o", ImportFile),
        bind!("secondary-alt-o", ImportFolder),
        bind!("secondary-alt-e", ExportWorkspace),
        bind!("secondary-/", ShowShortcuts),
        bind!("secondary-k", OpenPalette),
        bind!("secondary-f", FindInResponse),
        bind!("secondary-,", OpenSettings),
        bind!("secondary-p", OpenPalette),
        bind!("secondary-d", DuplicateItem),
        bind!("secondary-shift-r", RenameItem),
        bind!("secondary-backspace", DeleteItem),
        bind!("secondary-shift-c", ShowCode),
        bind!("secondary-alt-t", ToggleTheme),
        bind!("secondary-shift-s", ToggleFavorite),
        bind!("secondary-shift-f", SearchRequests),
        bind!("secondary-b", ToggleSidebar),
        bind!("secondary-alt-shift-o", RestoreWorkspace),
        bind!("secondary-alt-shift-e", ExportCollection),
        bind!("secondary-shift-d", ToggleRequestPanel),
        bind!("secondary-shift-y", CopyCode),
        bind!("secondary-shift-e", SwitchEnvironment),
        bind!("secondary-alt-f", SearchWorkspace),
        bind!("secondary-alt-n", NewWindow),
        bind!("secondary-+", ZoomIn),
        bind!("secondary-=", ZoomIn),
        bind!("secondary--", ZoomOut),
        bind!("secondary-0", ZoomReset),
    ];
    cx.bind_keys(bindings);
    let tree = KeyBindingContextPredicate::parse(TREE_CONTEXT).ok().map(std::rc::Rc::new);
    let in_tree = |keys: &str, action: Box<dyn Action>, cx: &mut App| {
        KeyBinding::load(keys, action, tree.clone(), false, None, cx).expect("a valid key binding")
    };
    let tree_bindings = [
        in_tree("up", Box::new(TreeUp), cx),
        in_tree("down", Box::new(TreeDown), cx),
        in_tree("right", Box::new(TreeExpand), cx),
        in_tree("left", Box::new(TreeCollapse), cx),
        // The last binding is the one the shortcuts dialog shows.
        in_tree("space", Box::new(TreeOpen), cx),
        in_tree("enter", Box::new(TreeOpen), cx),
        in_tree("escape", Box::new(TreeClearPicks), cx),
    ];
    cx.bind_keys(tree_bindings);
    // A focused dropdown (the method, the body type) binds the same keys to
    // its own confirm, and the deeper binding wins: send from there too.
    let in_select = KeyBindingContextPredicate::parse(&format!("{CONTEXT} > Select")).ok().map(std::rc::Rc::new);
    cx.bind_keys([KeyBinding::load("secondary-enter", Box::new(SendRequest), in_select, false, None, cx)
        .expect("a valid key binding")]);
}

impl Workbench {
    /// Hooks the actions up to the workbench's root element.
    pub(super) fn on_actions(&self, el: Div, cx: &mut Context<Self>) -> Div {
        el.key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &NewRequest, window, cx| this.new_request(None, None, window, cx)))
            .on_action(cx.listener(|this, _: &SendRequest, window, cx| {
                if matches!(this.main, Main::Request(_)) {
                    this.send(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Main::Request(id) = this.main.clone() {
                    this.close_tab(&id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| this.step_tab(-1, window, cx)))
            .on_action(cx.listener(|this, _: &OpenHistory, window, cx| this.open(Main::History, window, cx)))
            .on_action(cx.listener(|this, _: &SearchWorkspace, window, cx| this.show_search(window, cx)))
            .on_action(cx.listener(|this, _: &NewWindow, window, cx| this.new_window(window, cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| this.zoom(1, window, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, window, cx| this.zoom(-1, window, cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, window, cx| this.zoom(0, window, cx)))
            .on_action(cx.listener(|this, _: &NewEnvironment, window, cx| this.add_environment(window, cx)))
            .on_action(cx.listener(|this, _: &ImportCurl, window, cx| this.open_curl_import(window, cx)))
            .on_action(cx.listener(|this, _: &ImportFile, window, cx| this.import(window, cx)))
            .on_action(cx.listener(|this, _: &ImportFolder, window, cx| this.import_folder(window, cx)))
            .on_action(cx.listener(|this, _: &ExportWorkspace, window, cx| this.export(window, cx)))
            .on_action(cx.listener(|_, _: &ShowShortcuts, window, cx| show_shortcuts(window, cx)))
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| this.show_palette(window, cx)))
            .on_action(cx.listener(|this, _: &NewCollection, window, cx| this.new_collection(window, cx)))
            .on_action(cx.listener(|this, _: &FindInResponse, window, cx| {
                if matches!(this.main, Main::Request(_)) {
                    this.response.update(cx, |r, cx| r.find(window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.show_settings(window, cx)))
            .on_action(cx.listener(|this, _: &OpenGlobals, window, cx| this.open(Main::Globals, window, cx)))
            .on_action(cx.listener(|this, _: &OpenCookies, window, cx| this.show_cookies(window, cx)))
            .on_action(cx.listener(|this, _: &DuplicateItem, window, cx| {
                if matches!(this.main, Main::Request(_) | Main::Collection(_) | Main::Environment(_)) {
                    this.duplicate(this.main.clone(), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RenameItem, window, cx| {
                if this.main.is_item() {
                    this.rename(this.main.clone(), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteItem, window, cx| {
                if !this.picked.is_empty() {
                    this.delete_picked(window, cx);
                } else if this.main.is_item() {
                    this.delete(this.main.clone(), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowCode, window, cx| {
                if matches!(this.main, Main::Request(_)) {
                    this.show_code(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SwitchEnvironment, window, cx| {
                // The picker opens on Down, the way the keyboard opens it.
                this.sidebar_hidden = false;
                this.env_select.update(cx, |s, cx| s.focus(window, cx));
                window.dispatch_action(Box::new(gpui_kit::base::actions::SelectDown), cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CopyCode, window, cx| {
                if matches!(this.main, Main::Request(_)) {
                    this.copy_code(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleRequestPanel, _, cx| {
                if matches!(this.main, Main::Request(_)) {
                    this.collapse_request(!this.request_collapsed, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RestoreWorkspace, window, cx| this.confirm_restore(window, cx)))
            .on_action(cx.listener(|this, _: &ExportCollection, window, cx| {
                let open = match &this.main {
                    Main::Collection(id) => Some(id.clone()),
                    Main::Folder(id) => this.data.folders.iter().find(|f| &f.id == id).map(|f| f.collection_id.clone()),
                    Main::Request(id) => this.request(id).and_then(|r| r.collection_id.clone()),
                    _ => None,
                };
                if let Some(id) = open.or_else(|| this.data.collections.first().map(|c| c.id.clone())) {
                    this.open_collection_export(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_hidden = !this.sidebar_hidden;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SearchRequests, window, cx| {
                this.sidebar_hidden = false;
                this.search.update(cx, |s, cx| s.focus(window, cx));
                window.dispatch_action(Box::new(SelectAll), cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFavorite, window, cx| {
                if let Main::Request(id) = this.main.clone() {
                    this.toggle_favorite(&id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, window, cx| {
                let next = if cx.theme().is_dark() { Appearance::Light } else { Appearance::Dark };
                this.set_appearance(next, window, cx);
            }))
    }

    /// Moves to the tab `by` places along, wrapping around; from anything
    /// that isn't a tab, to the first or last.
    fn step_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len() as isize;
        if n == 0 {
            return;
        }
        let current = match &self.main {
            Main::Request(id) => self.tabs.iter().position(|t| t == id).map(|i| i as isize),
            _ => None,
        };
        let next = match current {
            Some(i) => (i + by).rem_euclid(n),
            None if by > 0 => 0,
            None => n - 1,
        };
        let id = self.tabs[next as usize].clone();
        self.open(Main::Request(id), window, cx);
    }
}

fn show_shortcuts(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, window, cx| {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let groups = GROUPS.iter().map(|(group, items)| (*group, *items, CONTEXT)).chain([(
            "keys.group_lists",
            LIST_KEYS,
            TREE_CONTEXT,
        )]);
        dialog.title(t!("sidebar.shortcuts").into_owned()).w(px(480.)).child(v_flex().gap_4().children(groups.map(
            |(group, items, context)| {
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(_rust_i18n_translate(&rust_i18n::locale(), group).into_owned()),
                    )
                    .children(items.iter().map(|(action, title)| {
                        h_flex()
                            .justify_between()
                            .py_1()
                            .border_b_1()
                            .border_color(border)
                            .text_sm()
                            .child(_rust_i18n_translate(&rust_i18n::locale(), title).into_owned())
                            .children(Kbd::binding_for_action(*action, Some(context), window))
                    }))
            },
        )))
    });
}
