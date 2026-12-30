//! Requests sent first: before a request whose Send-first names another, that
//! one goes out, with its scripts and extract rules, so whatever it sets,
//! such as a token, is there when this one is sent.

use super::*;
use reqlo_core::depends;

/// A request sent first, ready to go: what it is and what fills it.
struct First {
    request: ApiRequest,
    ancestors: Ancestors,
    vars: reqlo_core::template::VarMap,
}

impl Workbench {
    /// Sends the requests `request` names first, then sends it. Returns
    /// whether it took over the send.
    pub(super) fn send_first_then(
        &mut self,
        request: &ApiRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if request.mock.enabled || self.sent_first.take().as_deref() == Some(request.id.as_str()) {
            return false;
        }
        match depends::chain(&self.data.requests, &request.id) {
            Err(names) => {
                self.notify_error(t!("notice.run_first_loop", names = names).into_owned(), window, cx);
                true
            }
            Ok(chain) if chain.is_empty() => false,
            Ok(chain) => {
                self.in_flight = Some((request.id.clone(), None));
                self.editor.update(cx, |e, cx| e.set_sending(true, cx));
                self.response.update(cx, |r, cx| r.set_sending(true, cx));
                self.send_next_first(request.id.clone(), chain, window, cx);
                true
            }
        }
    }

    /// Whether the send of `id` is still going: not cancelled, nor replaced.
    fn still_sending(&self, id: &str) -> bool {
        self.in_flight.as_ref().is_some_and(|(rid, _)| rid == id)
    }

    fn stop_sending_first(&mut self, name: &str, why: String, window: &mut Window, cx: &mut Context<Self>) {
        self.in_flight = None;
        self.editor.update(cx, |e, cx| e.set_sending(false, cx));
        self.response.update(cx, |r, cx| r.set_sending(false, cx));
        self.notify_error(t!("notice.run_first_failed", name = name, error = why).into_owned(), window, cx);
    }

    /// Sends the first of `chain`, then the rest; then `id` itself, if it is
    /// still the open request.
    fn send_next_first(&mut self, id: String, mut chain: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.still_sending(&id) {
            return;
        }
        if chain.is_empty() {
            self.in_flight = None;
            if self.main == Main::Request(id.clone()) {
                self.sent_first = Some(id);
                self.send(window, cx);
            } else {
                self.response.update(cx, |r, cx| r.set_sending(false, cx));
            }
            return;
        }
        let Some(request) = self.request(&chain.remove(0)).cloned() else {
            return self.send_next_first(id, chain, window, cx);
        };
        let ancestors = self.ancestors_of(&request);
        let vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
        let pre = &request.pre_request_script;
        let task = if pre.enabled && !pre.source.trim().is_empty() {
            let context = match pre_script_context(&request, &ancestors, &vars) {
                Ok(c) => c,
                Err(e) => return self.stop_sending_first(&request.name, e, window, cx),
            };
            let source = pre.source.clone();
            Some(cx.background_spawn(async move { script::run_pre(&source, &context) }))
        } else {
            None
        };
        let first = First { request, ancestors, vars };
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match task {
                Some(task) => Some(task.await),
                None => None,
            };
            let _ = this.update_in(cx, |this, window, cx| this.transmit_first(id, chain, first, outcome, window, cx));
        })
        .detach();
    }

    fn transmit_first(
        &mut self,
        id: String,
        chain: Vec<String>,
        mut first: First,
        outcome: Option<script::Outcome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.still_sending(&id) {
            return;
        }
        let name = first.request.name.clone();
        let mut headers = Vec::new();
        if let Some(outcome) = outcome {
            if let Some(e) = outcome.error {
                let why = t!("notice.pre_script_failed", error = e).into_owned();
                return self.stop_sending_first(&name, why, window, cx);
            }
            first.vars.extend(outcome.environment.iter().cloned());
            if let Some(note) = self.save_script_variables(&outcome.environment, window, cx) {
                window.push_notification(note, cx);
            }
            headers = outcome.headers;
        }
        let prepared = match self.prepare_send(&first.request, &first.ancestors, &first.vars, headers) {
            Ok(p) => p,
            Err(e) => return self.stop_sending_first(&name, e, window, cx),
        };
        let (flight, result) = self.transmit(&first.request, &prepared);
        self.in_flight = Some((id.clone(), Some(flight)));
        let env = self.active_environment().map(|e| (e.id.clone(), e.name.clone()));
        let workspace_id = self.data.workspace.id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(response) = result.await else { return };
            // The post-response script still to run, if any; None to stop.
            let post = this.update_in(cx, |this, window, cx| {
                if !this.still_sending(&id) {
                    return None;
                }
                this.in_flight = Some((id.clone(), None));
                let entry = history_entry(&first.request, &prepared, &response, &workspace_id, env);
                if let Err(e) = this.store.add_history(&entry) {
                    eprintln!("reqlo: history not saved: {e}");
                }
                this.keep_cookies();
                this.responses.insert(first.request.id.clone(), response.clone());
                if !response.is_ok() {
                    let why = match &response.error {
                        Some(e) => e.clone(),
                        None => format!("{} {}", response.status, response.status_text),
                    };
                    this.stop_sending_first(&name, why, window, cx);
                    return None;
                }
                if let Some(note) = this.apply_extracts(&first.request, &response, window, cx) {
                    window.push_notification(note, cx);
                }
                let post = &first.request.post_response_script;
                if !post.enabled || post.source.trim().is_empty() {
                    return Some(None);
                }
                let (context, received) = post_script_context(&prepared, &first.vars, &response);
                let source = post.source.clone();
                Some(Some(cx.background_spawn(async move { script::run_post(&source, &context, &received) })))
            });
            let Ok(Some(post)) = post else { return };
            let outcome = match post {
                Some(task) => Some(task.await),
                None => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(outcome) = outcome {
                    if let Some(e) = &outcome.error {
                        let note = t!("notice.post_script_failed", error = e).into_owned();
                        window.push_notification(Notification::warning(format!("{name}: {note}")), cx);
                    } else if let Some(note) = this.save_script_variables(&outcome.environment, window, cx) {
                        window.push_notification(note, cx);
                    }
                }
                this.send_next_first(id, chain, window, cx);
            });
        })
        .detach();
    }

    /// The requests the open one may send first: the workspace's other HTTP
    /// requests that wouldn't make a loop, as (id, label).
    pub(super) fn send_first_choices(&self, id: &str) -> Vec<(String, String)> {
        let folder = |r: &ApiRequest| {
            let place = r.folder_id.as_deref().and_then(|f| self.data.folders.iter().find(|x| x.id == f));
            let place = place.map(|f| f.name.as_str()).or_else(|| {
                let c = r.collection_id.as_deref()?;
                self.data.collections.iter().find(|x| x.id == c).map(|c| c.name.as_str())
            });
            place.map(|p| format!("{p} / ")).unwrap_or_default()
        };
        self.data
            .requests
            .iter()
            .filter(|r| r.protocol == Protocol::Http && depends::allowed(&self.data.requests, id, &r.id))
            .map(|r| (r.id.clone(), format!("{}{}", folder(r), r.name)))
            .collect()
    }
}
