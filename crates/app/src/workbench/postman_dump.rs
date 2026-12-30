//! Postman's "Export data": every collection, environment and the globals
//! of an account, brought in at once.

use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::{Environment, merge_variables, now_ms};
use reqlo_core::postman_dump::Dump;
use rust_i18n::t;

use crate::i18n::plural;

use super::Workbench;

impl Workbench {
    pub(super) fn import_postman_dump(&mut self, dump: Dump, window: &mut Window, cx: &mut Context<Self>) {
        let ws_id = self.data.workspace.id.clone();
        let mut collections = 0;
        let mut warnings = dump.warnings;
        for export in dump.collections {
            match self.store.import(export, &ws_id) {
                Ok(_) => collections += 1,
                Err(e) => warnings.push(t!("import.failed", error = e).into_owned()),
            }
        }
        let environments = dump.environments.len();
        for (name, variables) in dump.environments {
            // An environment of the same name takes the new variables.
            let mut env = self.data.environments.iter().find(|e| e.name == name).cloned().unwrap_or_else(|| {
                Environment { workspace_id: ws_id.clone(), name: name.clone(), ..Environment::default() }
            });
            merge_variables(&mut env.variables, &variables);
            self.persist(&env, window, cx);
        }
        let globals = dump.globals.len();
        if globals > 0 {
            merge_variables(&mut self.data.workspace.globals, &dump.globals);
            self.data.workspace.updated_at = now_ms();
            let ws = self.data.workspace.clone();
            self.persist(&ws, window, cx);
        }
        self.reload(window, cx);
        self.refresh_env_select(window, cx);
        let message = t!(
            "postman_dump.done",
            collections = plural("postman_dump.collections", collections),
            environments = plural("count.environments", environments),
            globals = plural("count.variables", globals)
        );
        // One notice: a second one would take the first's place.
        if warnings.is_empty() {
            window.push_notification(Notification::success(message.into_owned()), cx);
        } else {
            let mut lines: Vec<String> = warnings.iter().take(4).cloned().collect();
            if warnings.len() > 4 {
                lines.push(t!("notice.and_more", n = warnings.len() - 4).into_owned());
            }
            window.push_notification(
                Notification::warning(lines.join("\n")).title(message.into_owned()).autohide(false),
                cx,
            );
        }
    }
}
