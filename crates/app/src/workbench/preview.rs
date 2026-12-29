//! On an environment's or the globals' page: how the request opened last
//! fills in with these variables, and which of its variables are missing.

use std::collections::BTreeSet;

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use reqlo_core::model::{Environment, Kv};
use reqlo_core::resolve;
use reqlo_core::template::VarMap;
use rust_i18n::t;

use super::{Main, Workbench};

/// Header values that are credentials whatever they hold.
fn is_sensitive_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["authorization", "proxy-authorization", "cookie"].contains(&name.as_str())
        || ["key", "token", "secret", "password"].iter().any(|w| name.contains(w))
}

fn mask(value: &str) -> String {
    if value.is_empty() { String::new() } else { "••••••".into() }
}

impl Workbench {
    pub(super) fn render_request_preview(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let note = |text: String| {
            div()
                .mt_1()
                .px_4()
                .py_5()
                .rounded_lg()
                .border_1()
                .border_dashed()
                .border_color(theme.border)
                .text_sm()
                .text_color(muted)
                .child(text)
        };
        let Some(request) = self.last_request.as_deref().and_then(|id| self.request(id)) else {
            return note(t!("preview.open_one").into_owned().into()).into_any_element();
        };
        let (environment, alone) = match &self.main {
            Main::Environment(id) => (self.data.environments.iter().find(|e| &e.id == id), false),
            _ => (None, true),
        };
        let ancestors = self.ancestors_of(request);
        let vars = resolve::variables(Some(&self.data.workspace), &ancestors, environment);
        let now = reqlo_core::now_ms();
        let parts = resolve::resolve_parts(request, &ancestors, &vars, now);
        // With no variables at all, every name the request uses is unresolved.
        let used: BTreeSet<String> =
            resolve::resolve_parts(request, &ancestors, &VarMap::new(), now).unresolved.into_iter().collect();
        let missing: BTreeSet<&String> = parts.unresolved.iter().collect();
        let inherited = ancestors.variables();
        let secrets = secret_names(&self.data.workspace.globals, environment, &inherited);

        let name = if request.name.trim().is_empty() { t!("sidebar.untitled") } else { request.name.as_str().into() };
        let hint = if alone {
            t!("preview.globals_alone", name = name).into_owned()
        } else {
            t!("preview.with_environment", name = name).into_owned()
        };
        let mono = theme.mono_font_family.clone();
        let row = |label: std::borrow::Cow<'static, str>, value: AnyElement| {
            h_flex()
                .items_start()
                .gap_3()
                .py_1p5()
                .border_b_1()
                .border_color(theme.border.opacity(0.6))
                .child(div().w(px(96.)).flex_none().text_sm().text_color(muted).child(label))
                .child(div().flex_1().min_w_0().font_family(mono.clone()).text_xs().child(value))
        };
        let headers = if parts.headers.is_empty() {
            div().text_color(muted).child(t!("preview.none").into_owned()).into_any_element()
        } else {
            v_flex()
                .gap_0p5()
                .children(parts.headers.iter().map(|(k, v)| {
                    let v = if is_sensitive_header(k) { mask(v) } else { v.clone() };
                    h_flex().gap_2().child(div().text_color(muted).child(format!("{k}:"))).child(v)
                }))
                .into_any_element()
        };
        let url = if parts.url.is_empty() { "—".to_owned() } else { parts.url.clone() };
        let chips = if used.is_empty() {
            div().text_color(muted).child("This request uses no {{variables}}.").into_any_element()
        } else {
            h_flex()
                .flex_wrap()
                .gap_1p5()
                .children(used.iter().map(|name| {
                    let gone = missing.contains(name);
                    let value = match vars.get(name) {
                        Some(v) if v.is_empty() => "empty".to_owned(),
                        Some(v) if secrets.contains(name.as_str()) => mask(v),
                        Some(v) => v.chars().take(40).collect(),
                        None => String::new(),
                    };
                    h_flex()
                        .gap_1()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .border_1()
                        .when(gone, |el| {
                            el.border_color(theme.warning.opacity(0.4))
                                .bg(theme.warning.opacity(0.1))
                                .text_color(theme.warning)
                        })
                        .when(!gone, |el| el.border_color(theme.border).bg(theme.muted))
                        .child(name.clone())
                        .child(div().text_color(muted).child(if gone {
                            t!("preview.missing").into_owned()
                        } else {
                            value
                        }))
                }))
                .into_any_element()
        };
        v_flex()
            .max_w(px(820.))
            .child(div().pb_1().text_sm().text_color(muted).child(hint))
            .child(row(t!("preview.url"), format!("{} {url}", parts.method.as_str()).into_any_element()))
            .child(row(t!("page.headers"), headers))
            .child(row(t!("page.variables"), chips))
            .into_any_element()
    }
}

/// Variables marked secret anywhere the request's values come from.
fn secret_names<'a>(globals: &'a [Kv], environment: Option<&'a Environment>, inherited: &'a [Kv]) -> BTreeSet<&'a str> {
    globals
        .iter()
        .chain(environment.map(|e| e.variables.as_slice()).unwrap_or_default())
        .chain(inherited)
        .filter(|kv| kv.secret == Some(true))
        .map(|kv| kv.key.as_str())
        .collect()
}
