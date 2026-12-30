//! Running every request under a collection or folder, one after another,
//! through the same steps as Send: token renewal, pre-request script, the
//! request, history, extracts, post-response script and checks. A run
//! keeps quiet about each request; its rows say what happened.

use std::time::Duration;

use gpui_kit::{prelude::*, *};
use reqlo_core::model::ApiRequest;
use reqlo_core::{Ancestors, check, oauth2, resolve, runner, script};

use super::{
    Main, TokenRenewal, Workbench, history_entry, post_script_context, pre_script_context, read_token, token_renewal,
};
use crate::assertion_editor::Received;
use crate::net::Response;
use crate::runner_view::{Row, RowState, RunnerEvent, RunnerView};
use crate::theme::request_badge;

const OPTIONS_SETTING: &str = "runnerOptions";

/// The run going on, if any.
pub(super) struct Run {
    target: Main,
    generation: u64,
}

/// Why a request in a run went no further: it failed, or the run stopped.
enum Halt {
    Failed(Box<runner::Result>),
    Stopped,
}

impl From<String> for Halt {
    fn from(error: String) -> Self {
        Halt::Failed(Box::new(runner::Result::failed(error)))
    }
}

impl Workbench {
    pub(super) fn restore_runner_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.store.setting(OPTIONS_SETTING).ok().flatten().unwrap_or_default();
        let mut parts = saved.split(',');
        let delay = runner::parse_delay(parts.next().unwrap_or("0"));
        let stop = parts.next() == Some("true");
        let repeat = runner::parse_iterations(parts.next().unwrap_or("1"));
        let retries = runner::parse_retries(parts.next().unwrap_or("0"));
        self.runner.update(cx, |r, cx| r.set_options((delay, stop, repeat, retries), window, cx));
        self.refresh_runs(cx);
    }

    /// Shows a kept run, against the one before it of the same target.
    fn show_record(&mut self, record: runner::Record, cx: &mut Context<Self>) {
        let before = self.store.run_before(&record).ok().flatten();
        let comparison = before.map(|b| (runner::compare(&b, &record), b.finished_at));
        self.runner.update(cx, |r, cx| {
            r.show_record(record, cx);
            if let Some((changes, at)) = comparison {
                r.set_comparison(changes, at, cx);
            }
        });
    }

    /// Lists the workspace's kept runs in the Runner.
    pub(super) fn refresh_runs(&mut self, cx: &mut Context<Self>) {
        let past = self.store.runs(&self.data.workspace.id).unwrap_or_default();
        // Nothing run since the app opened: the latest kept run, so the
        // Runner has something to show.
        let latest = (self.run.is_none() && !self.runner.read(cx).has_run())
            .then(|| past.first())
            .flatten()
            .and_then(|p| self.store.get::<runner::Record>(&p.id).ok().flatten());
        if let Some(record) = latest {
            self.last_run_target = Some(match record.kind.as_str() {
                "Folder" => Main::Folder(record.target_id.clone()),
                _ => Main::Collection(record.target_id.clone()),
            });
            self.show_record(record, cx);
        }
        self.runner.update(cx, |r, cx| r.set_past(past, cx));
    }

    pub(super) fn on_runner_event(
        &mut self,
        _: &Entity<RunnerView>,
        event: &RunnerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RunnerEvent::Run => {
                if let Some(target) = self.last_run_target.clone() {
                    self.start_run(target, window, cx);
                }
            }
            RunnerEvent::Stop => self.stop_run(Some("Stopped.".into()), cx),
            RunnerEvent::Export(format) => {
                let (name, contents) = self.runner.read(cx).report(*format);
                self.save_export(name, Ok(contents), None, window, cx);
            }
            RunnerEvent::ShowPast(id) => {
                if self.run.is_some() {
                    return;
                }
                match self.store.get::<runner::Record>(id) {
                    Ok(Some(record)) => {
                        self.last_run_target = Some(match record.kind.as_str() {
                            "Folder" => Main::Folder(record.target_id.clone()),
                            _ => Main::Collection(record.target_id.clone()),
                        });
                        self.show_record(record, cx);
                    }
                    Ok(None) => self.refresh_runs(cx),
                    Err(e) => self.notify_error(format!("Couldn't load the run: {e}"), window, cx),
                }
            }
            RunnerEvent::Open(id) => {
                if self.request(id).is_some() {
                    self.open(Main::Request(id.clone()), window, cx);
                }
            }
        }
    }

    /// Runs the collection or folder, or shows its run when it's already going.
    pub(super) fn start_run(&mut self, target: Main, window: &mut Window, cx: &mut Context<Self>) {
        if self.run.as_ref().is_some_and(|r| r.target == target) {
            return self.open(Main::Runner, window, cx);
        }
        let (kind, label, collection, folder) = match &target {
            Main::Collection(id) => {
                let Some(c) = self.data.collections.iter().find(|c| &c.id == id) else { return };
                ("Collection", c.name.clone(), id.clone(), None)
            }
            Main::Folder(id) => {
                let Some(f) = self.data.folders.iter().find(|f| &f.id == id) else { return };
                ("Folder", f.name.clone(), f.collection_id.clone(), Some(id.clone()))
            }
            _ => return,
        };
        self.stop_run(None, cx);

        let (requests, skipped) =
            runner::requests_in_order(&collection, folder.as_deref(), &self.data.requests, &self.data.folders);
        // The data file's rows, or repeats with no extra variables.
        let data = self.runner.read(cx).iterations(cx);
        let iterations = data.as_ref().map_or(0, Vec::len);
        let passes: Vec<(Option<usize>, runner::Iteration)> = match data {
            Some(rows) => rows.into_iter().enumerate().map(|(ix, row)| (Some(ix + 1), row)).collect(),
            None => vec![(None, Vec::new())],
        };
        let mut rows: Vec<Row> = Vec::new();
        let mut steps: Vec<(String, std::rc::Rc<(usize, runner::Iteration)>)> = Vec::new();
        for (iteration, values) in passes {
            let values = std::rc::Rc::new((iteration.unwrap_or(1), values));
            for r in &requests {
                let (label, color) = request_badge(r, cx);
                rows.push(Row {
                    id: r.id.clone(),
                    iteration,
                    name: r.name.clone(),
                    badge: (label.into(), color),
                    state: RowState::Pending,
                });
                steps.push((r.id.clone(), values.clone()));
            }
        }
        let (delay, stop_on_failure, repeat, retries) = self.runner.read(cx).options(cx);
        let _ = self.store.set_setting(OPTIONS_SETTING, Some(&format!("{delay},{stop_on_failure},{repeat},{retries}")));

        self.run_generation += 1;
        let generation = self.run_generation;
        self.run = Some(Run { target: target.clone(), generation });
        self.last_run_target = Some(target);
        self.runner.update(cx, |r, cx| r.start(kind, label, rows, skipped, iterations, cx));
        self.open(Main::Runner, window, cx);

        cx.spawn_in(window, async move |this, cx| {
            let mut stopped = None;
            for (ix, (id, values)) in steps.iter().enumerate() {
                if ix > 0 && delay > 0 {
                    cx.background_executor().timer(Duration::from_millis(delay)).await;
                }
                let live = this
                    .update(cx, |this, cx| {
                        let live = this.run_is(generation);
                        if live {
                            this.runner.update(cx, |r, cx| r.set_row(ix, RowState::Running, cx));
                        }
                        live
                    })
                    .unwrap_or(false);
                if !live {
                    return;
                }
                let mut attempt = 1;
                let (mut result, rules) = loop {
                    let (result, rules) = match run_one(&this, generation, id, values, cx).await {
                        Ok((result, rules)) => (result, rules),
                        Err(Halt::Failed(result)) => (*result, Vec::new()),
                        Err(Halt::Stopped) => return,
                    };
                    if attempt > retries || !runner::worth_retrying(&result) {
                        break (result, rules);
                    }
                    cx.background_executor().timer(Duration::from_millis(runner::retry_wait_ms(attempt))).await;
                    if !this.update(cx, |this, _| this.run_is(generation)).unwrap_or(false) {
                        return;
                    }
                    attempt += 1;
                };
                runner::record_attempts(&mut result, attempt);
                let passed = result.passed(&rules);
                let carry_on = this
                    .update(cx, |this, cx| {
                        if !this.run_is(generation) {
                            return false;
                        }
                        this.runner.update(cx, |r, cx| r.set_row(ix, RowState::Done { result, passed }, cx));
                        true
                    })
                    .unwrap_or(false);
                if !carry_on {
                    return;
                }
                if stop_on_failure && !passed && ix + 1 < steps.len() {
                    stopped = Some("Stopped at the first failure.".to_string());
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.run_is(generation) {
                    this.stop_run(stopped, cx);
                }
            });
        })
        .detach();
    }

    fn run_is(&self, generation: u64) -> bool {
        self.run.as_ref().is_some_and(|r| r.generation == generation)
    }

    /// Ends the run going on, saying why when it ended early.
    pub(super) fn stop_run(&mut self, why: Option<String>, cx: &mut Context<Self>) {
        let Some(run) = self.run.take() else { return };
        if let Some(flight) = self.run_flight.take() {
            flight.cancel();
        }
        self.runner.update(cx, |r, cx| r.finish(why, cx));
        let target_id = match &run.target {
            Main::Collection(id) | Main::Folder(id) => id.as_str(),
            _ => "",
        };
        if let Some(record) = self.runner.read(cx).record(&self.data.workspace.id, target_id) {
            if let Err(e) = self.store.add_run(&record) {
                eprintln!("reqlo: couldn't keep the run: {e}");
            }
            if let Ok(Some(before)) = self.store.run_before(&record) {
                let changes = runner::compare(&before, &record);
                self.runner.update(cx, |r, cx| r.set_comparison(changes, before.finished_at, cx));
            }
            self.refresh_runs(cx);
        }
        cx.notify();
    }

    /// The request as it stands, with what it inherits and the data file's
    /// values for this iteration, which win over the environment's.
    fn run_context(
        &self,
        id: &str,
        (pass, values): &(usize, runner::Iteration),
    ) -> Result<(ApiRequest, Ancestors, reqlo_core::template::VarMap), String> {
        let request = self.request(id).cloned().ok_or("This request was deleted.")?;
        if request.url.trim().is_empty() && !request.mock.enabled {
            return Err("The request has no URL.".into());
        }
        let ancestors = self.ancestors_of(&request);
        let mut vars = resolve::variables(Some(&self.data.workspace), &ancestors, self.active_environment());
        vars.insert(reqlo_core::template::ITERATION.to_string(), pass.to_string());
        vars.extend(values.iter().cloned());
        Ok((request, ancestors, vars))
    }
}

/// Sends one request of a run, returning what came of it and the rules it
/// was checked against.
async fn run_one(
    this: &WeakEntity<Workbench>,
    generation: u64,
    id: &str,
    values: &(usize, runner::Iteration),
    cx: &mut AsyncWindowContext,
) -> Result<(runner::Result, Vec<reqlo_core::model::AssertionRule>), Halt> {
    // Each step runs on the workbench, and finds the run stopped, or the
    // window gone, as a reason to go no further.
    macro_rules! step {
        ($body:expr) => {
            this.update_in(cx, |this, window, cx| {
                if !this.run_is(generation) {
                    return Err(Halt::Stopped);
                }
                #[allow(clippy::redundant_closure_call)]
                ($body)(this, window, cx)
            })
            .map_err(|_| Halt::Stopped)
            .and_then(|r| r)
        };
    }

    // An expired OAuth token first.
    let renewal = step!(|this: &mut Workbench, _: &mut Window, _: &mut Context<Workbench>| {
        let (request, ancestors, vars) = this.run_context(id, values)?;
        if request.mock.enabled {
            return Ok(None);
        }
        let Some(renewal) = token_renewal(&request, &ancestors, &vars)? else { return Ok(None) };
        let (flight, response) = this.net.send(oauth2::token_request(&renewal.token_url, &renewal.form));
        this.run_flight = Some(flight);
        Ok(Some((renewal, response, this.active_env.clone())))
    })?;
    if let Some((TokenRenewal { owner, previous, .. }, response, environment)) = renewal {
        let response = response.await.map_err(|_| Halt::Stopped)?;
        step!(|this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
            this.run_flight = None;
            let token = read_token(&response, environment.as_deref(), previous.as_ref())
                .map_err(|e| format!("Couldn't renew the expired OAuth 2.0 token: {e}"))?;
            this.store_token(owner, token, window, cx);
            Ok(())
        })?;
    }

    // The pre-request script.
    let (request, ancestors, mut vars, pre) =
        step!(|this: &mut Workbench, _: &mut Window, _: &mut Context<Workbench>| {
            let (request, ancestors, vars) = this.run_context(id, values)?;
            let script = &request.pre_request_script;
            let pre = if script.enabled && !script.source.trim().is_empty() {
                Some((script.source.clone(), pre_script_context(&request, &ancestors, &vars)?))
            } else {
                None
            };
            Ok((request, ancestors, vars, pre))
        })?;
    // Values a script or extract set with no environment to keep them in.
    let mut unkept: Vec<String> = Vec::new();
    let mut script_headers = Vec::new();
    if let Some((source, context)) = pre {
        let outcome = cx.background_spawn(async move { script::run_pre(&source, &context) }).await;
        if let Some(e) = outcome.error {
            return Err(format!("The pre-request script failed, so nothing was sent: {e}").into());
        }
        vars.extend(outcome.environment.iter().cloned());
        script_headers = outcome.headers;
        let kept = step!(|this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
            Ok(this.save_script_variables(&outcome.environment, window, cx).is_none())
        })?;
        if !kept {
            unkept.extend(outcome.environment.iter().map(|(k, _)| k.clone()));
        }
    }

    // The request.
    let (prepared, response) = step!(|this: &mut Workbench, _: &mut Window, _: &mut Context<Workbench>| {
        let prepared = this.prepare_send(&request, &ancestors, &vars, script_headers.clone())?;
        let (flight, response) = this.transmit(&request, &prepared);
        this.run_flight = Some(flight);
        Ok((prepared, response))
    })?;
    let response: Response = response.await.map_err(|_| Halt::Stopped)?;

    // What came back: history, extracts, checks.
    let post = step!(|this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
        this.run_flight = None;
        let env = this.active_environment().map(|e| (e.id.clone(), e.name.clone()));
        let entry = history_entry(&request, &prepared, &response, &this.data.workspace.id, env);
        if let Err(e) = this.store.add_history(&entry) {
            eprintln!("reqlo: history not saved: {e}");
        }
        this.note_sent(window, cx);
        if this.main == Main::History {
            this.refresh_history(window, cx);
        }
        let extracts_unkept: Vec<String> = if this.active_env.is_none() {
            check::active_extracts(&request.extracts).map(|r| r.variable_name.clone()).collect()
        } else {
            Vec::new()
        };
        let _ = this.apply_extracts(&request, &response, window, cx);
        this.finish(request.id.clone(), response.clone(), window, cx);
        let script = &request.post_response_script;
        Ok(((script.enabled && !script.source.trim().is_empty()).then(|| script.source.clone()), extracts_unkept))
    })?;
    let (post, extracts_unkept) = post;
    unkept.extend(extracts_unkept);

    let received = Received::of(&response);
    let mut result = runner::Result {
        error: response.error.clone(),
        status: received.status.filter(|s| *s > 0),
        status_text: response.status_text.clone(),
        ok: response.is_ok(),
        duration_ms: received.duration_ms,
        assertions: check::evaluate(&request.assertions, &received.observed()),
        ..runner::Result::default()
    };
    if let Some(source) = post {
        let (context, answer) = post_script_context(&prepared, &vars, &response);
        let outcome = cx.background_spawn(async move { script::run_post(&source, &context, &answer) }).await;
        result.tests = outcome.tests;
        result.script_error = outcome.error.clone();
        if outcome.error.is_none() {
            let kept = step!(|this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
                Ok(this.save_script_variables(&outcome.environment, window, cx).is_none())
            })?;
            if !kept {
                unkept.extend(outcome.environment.iter().map(|(k, _)| k.clone()));
            }
        }
    }
    unkept.dedup();
    if !unkept.is_empty() {
        result.note = Some(format!(
            "{} {} kept: select an environment to keep what requests set.",
            unkept.join(", "),
            if unkept.len() == 1 { "wasn't" } else { "weren't" }
        ));
    }
    Ok((result, request.assertions.clone()))
}
