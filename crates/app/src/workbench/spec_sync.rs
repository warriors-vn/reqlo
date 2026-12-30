//! Syncing a collection made from an OpenAPI file with that file, after the
//! spec changed: new operations come in, hand edits stay.

use super::*;
use reqlo_core::openapi_sync;

impl Workbench {
    /// The collection `target` is and the spec file it was made from, when
    /// it was made from one.
    pub(super) fn spec_of(&self, target: &Main) -> Option<(String, String)> {
        let Main::Collection(id) = target else { return None };
        let c = self.data.collections.iter().find(|c| &c.id == id)?;
        Some((id.clone(), c.spec_source.clone()?))
    }

    pub(super) fn sync_spec(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, path)) = self.spec_of(&Main::Collection(id.to_owned())) else { return };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                let message = t!("notice.read_failed", path = path, error = e).into_owned();
                return self.notify_error(message, window, cx);
            }
        };
        let spec = match import::parse(&text) {
            Ok(import::Imported { source: Source::OpenApi, export: Export::Collection(c), .. }) => c,
            Ok(_) => return self.notify_error(t!("spec_sync.not_openapi", path = path).into_owned(), window, cx),
            Err(e) => return self.notify_error(e, window, cx),
        };
        let Some(collection) = self.data.collections.iter().find(|c| c.id == id).cloned() else { return };
        let plan = openapi_sync::plan(&collection, &self.data.folders, &self.data.requests, &spec);
        if let Some(c) = &plan.collection {
            self.persist(c, window, cx);
        }
        for f in &plan.folders {
            self.persist(f, window, cx);
        }
        for r in plan.added.iter().chain(&plan.updated) {
            self.persist(r, window, cx);
        }
        self.reload(window, cx);
        self.open(self.main.clone(), window, cx);
        let name = &collection.name;
        let message = if plan.is_empty() {
            t!("spec_sync.same", name = name).into_owned()
        } else {
            t!("spec_sync.done", name = name, added = plan.added.len(), updated = plan.updated.len()).into_owned()
        };
        window.push_notification(Notification::success(message), cx);
        if !plan.gone.is_empty() {
            let names = plan.gone.iter().map(|n| format!("“{n}”")).collect::<Vec<_>>().join(", ");
            let message = format!("{} {names}", plural("spec_sync.gone", plan.gone.len()));
            window.push_notification(Notification::warning(message), cx);
        }
    }
}
