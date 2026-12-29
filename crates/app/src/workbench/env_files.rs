//! Environments to and from files: `.env` files, Postman environment and
//! globals exports, and Hoppscotch environments.

use gpui_kit::component::{
    IconName, Sizable as _, WindowExt as _,
    button::Button,
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::{Environment, Kv, merge_variables, now_ms};
use reqlo_core::{dotenv, hoppscotch, postman_env, redact};
use rust_i18n::t;

use crate::i18n::plural;

use super::{Main, Workbench, notify_warnings, slug};

/// Variables read from a file, before they go anywhere.
pub(super) struct Incoming {
    /// The environment the file suggests.
    name: String,
    /// The file is Postman's globals.
    globals: bool,
    variables: Vec<Kv>,
    warnings: Vec<String>,
}

impl Incoming {
    /// A `.env` file or a Postman environment or globals export, by its name
    /// and contents; `None` for any other file.
    pub(super) fn read(file_name: &str, text: &str) -> Option<Self> {
        if let Some(p) = postman_env::read(text) {
            return Some(Self { name: p.name, globals: p.globals, variables: p.variables, warnings: Vec::new() });
        }
        if let Some((name, variables, left)) = hoppscotch::read_environment(text) {
            let warnings = match left {
                0 => Vec::new(),
                n => vec![t!("envfiles.only_first", n = n).into_owned()],
            };
            return Some(Self { name, globals: false, variables, warnings });
        }
        if !dotenv::is_env_file(file_name) {
            return None;
        }
        let parsed = dotenv::parse(text);
        Some(Self {
            name: dotenv::environment_name(file_name),
            globals: false,
            variables: dotenv::variables(&parsed.pairs),
            warnings: parsed.warnings,
        })
    }

    /// Any file at all, for the environment page's Import: what isn't a
    /// Postman export is read as a `.env` file.
    fn read_any(file_name: &str, text: &str) -> Self {
        Self::read(file_name, text).unwrap_or_else(|| {
            let parsed = dotenv::parse(text);
            Self {
                name: dotenv::environment_name(file_name),
                globals: false,
                variables: dotenv::variables(&parsed.pairs),
                warnings: parsed.warnings,
            }
        })
    }
}

#[derive(Clone, Copy)]
enum EnvFormat {
    Postman,
    Dotenv,
}

impl Workbench {
    pub(super) fn env_import_button(&self, env_id: &str, cx: &mut Context<Self>) -> Button {
        let id = env_id.to_owned();
        Button::new("settings-import-env")
            .small()
            .icon(IconName::ArrowDown)
            .label(t!("common.import").into_owned())
            .tooltip(t!("envfiles.import_tip").into_owned())
            .on_click(cx.listener(move |this, _, window, cx| this.pick_env_file(id.clone(), window, cx)))
    }

    pub(super) fn env_export_button(&self, env_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let id = env_id.to_owned();
        Button::new("settings-export-env")
            .small()
            .icon(IconName::ArrowUp)
            .label(t!("common.export").into_owned())
            .dropdown_menu(move |menu, _, _| {
                let item = |label: String, format: EnvFormat| {
                    let (this, id) = (this.clone(), id.clone());
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.export_environment(&id, format, window, cx));
                    })
                };
                menu.item(item("Postman environment".into(), EnvFormat::Postman))
                    .item(item(t!("envfiles.dotenv").into_owned(), EnvFormat::Dotenv))
            })
            .into_any_element()
    }

    /// Asks for a file and writes its variables into the environment `env_id`.
    fn pick_env_file(&mut self, env_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let paths = crate::files::pick(false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = paths.await.and_then(|p| p.into_iter().next()) else { return };
            let _ = this.update_in(cx, |this, window, cx| match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let incoming = Incoming::read_any(&name, &text);
                    this.import_variables(Some(env_id.clone()), &name, incoming, window, cx)
                }
                Err(e) => this.notify_error(format!("Couldn't read {}: {e}", path.display()), window, cx),
            });
        })
        .detach();
    }

    /// A file's variables into the environment `env_id`. Without one, a
    /// globals file goes into the globals, and an environment file into the
    /// environment of the same name, made if there's none.
    pub(super) fn import_variables(
        &mut self,
        env_id: Option<String>,
        file_name: &str,
        incoming: Incoming,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if incoming.variables.is_empty() {
            let why = incoming.warnings.first().cloned().unwrap_or_else(|| t!("envfiles.empty").into_owned());
            return self.notify_error(format!("Nothing to import from {file_name}. {why}"), window, cx);
        }
        if env_id.is_none() && incoming.globals {
            let (added, updated) = merge_variables(&mut self.data.workspace.globals, &incoming.variables);
            self.data.workspace.updated_at = now_ms();
            let ws = self.data.workspace.clone();
            self.persist(&ws, window, cx);
            self.reload(window, cx);
            self.open(Main::Globals, window, cx);
            let message = match updated {
                0 => t!("envfiles.globals_added", variables = plural("count.variables", added), file = file_name)
                    .into_owned(),
                _ => t!(
                    "envfiles.globals_updated",
                    variables = plural("count.variables", added),
                    updated = updated,
                    file = file_name
                )
                .into_owned(),
            };
            return window.push_notification(Notification::success(message), cx);
        }
        let existing = match &env_id {
            Some(id) => self.data.environments.iter().find(|e| e.id == *id),
            None => self.data.environments.iter().find(|e| e.name == incoming.name),
        }
        .cloned();
        let is_new = existing.is_none();
        let mut env = existing.unwrap_or_else(|| Environment {
            workspace_id: self.data.workspace.id.clone(),
            name: incoming.name.clone(),
            ..Environment::default()
        });
        let (added, updated) = merge_variables(&mut env.variables, &incoming.variables);
        self.persist(&env, window, cx);
        let id = env.id.clone();
        self.reload(window, cx);
        if is_new {
            self.refresh_env_select(window, cx);
        }
        self.open(Main::Environment(id), window, cx);
        let message = match (is_new, updated) {
            (true, _) => {
                t!("envfiles.created", name = env.name, variables = plural("count.variables", added)).into_owned()
            }
            (false, 0) if added == 0 => t!("envfiles.nothing_new", file = file_name, name = env.name).into_owned(),
            (false, 0) => {
                t!("envfiles.added", variables = plural("count.variables", added), name = env.name, file = file_name)
                    .into_owned()
            }
            (false, _) => t!(
                "envfiles.added_updated",
                variables = plural("count.variables", added),
                name = env.name,
                updated = updated,
                file = file_name
            )
            .into_owned(),
        };
        window.push_notification(Notification::success(message), cx);
        if !incoming.warnings.is_empty() {
            notify_warnings(&incoming.warnings, window, cx);
        }
    }

    fn export_environment(&mut self, id: &str, format: EnvFormat, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env) = self.data.environments.iter().find(|e| e.id == id) else { return };
        let mut variables = env.variables.clone();
        let mut redactor = redact::Redactor::default();
        redactor.variables(&mut variables);
        let mut notes: Vec<String> = redact::summary(redactor.left_out).into_iter().collect();
        let base = slug(&env.name);
        let (file, text) = match format {
            EnvFormat::Postman => {
                (format!("{base}.postman_environment.json"), postman_env::write(&env.name, &variables))
            }
            EnvFormat::Dotenv => {
                let (text, skipped) = dotenv::write(&env.name, &variables);
                if skipped > 0 {
                    notes.push(t!("envfiles.skipped", variables = plural("count.variables", skipped)).into_owned());
                }
                (format!(".env.{base}"), text)
            }
        };
        let note = (!notes.is_empty()).then(|| notes.join(" "));
        self.save_export(file, Ok(text), note, window, cx);
    }
}
