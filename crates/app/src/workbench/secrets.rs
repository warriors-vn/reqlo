//! Reading the secrets that variables point at in 1Password, Bitwarden or
//! Vault (see [`reqlo_core::secret_ref`]) before a send or a run needs them.

use super::*;
use reqlo_core::secret_ref;

impl Workbench {
    /// The references not read lately among the variables each of these
    /// places sees.
    pub(super) fn unread_secrets(&self, places: impl IntoIterator<Item = Ancestors>) -> Vec<String> {
        let mut unread: Vec<String> = places
            .into_iter()
            .flat_map(|ancestors| {
                let vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
                secret_ref::unread(&vars)
            })
            .collect();
        unread.sort();
        unread.dedup();
        unread
    }

    /// Reads `references` with their tools in the background, then carries
    /// on with `then`. While a send waits (`sending` names its request) it
    /// shows as sending and can be cancelled.
    pub(super) fn read_secrets_then(
        &mut self,
        references: Vec<String>,
        sending: Option<String>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = &sending {
            self.in_flight = Some((id.clone(), None));
            self.editor.update(cx, |e, cx| e.set_sending(true, cx));
            self.response.update(cx, |r, cx| r.set_sending(true, cx));
        }
        let task = cx.background_spawn(async move { secret_ref::read_all(&references) });
        cx.spawn_in(window, async move |this, cx| {
            let read = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(id) = &sending {
                    // Cancelled, or another send took over.
                    if this.in_flight.as_ref().is_none_or(|(rid, flight)| rid != id || flight.is_some()) {
                        return;
                    }
                    this.in_flight = None;
                    this.editor.update(cx, |e, cx| e.set_sending(false, cx));
                    this.response.update(cx, |r, cx| r.set_sending(false, cx));
                }
                match read {
                    Ok(()) => then(this, window, cx),
                    Err(e) => this.notify_error(e, window, cx),
                }
            });
        })
        .detach();
    }
}
