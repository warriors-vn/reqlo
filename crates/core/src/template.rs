//! `{{variable}}` substitution and URL clean-up.

use std::collections::{BTreeSet, HashMap};

use crate::model::Kv;

/// Variable name → value, later sources winning.
pub type VarMap = HashMap<String, String>;

/// Builds the variable map from lists given least specific first (globals,
/// collection, folders, environment): a later row replaces an earlier one.
/// Disabled and keyless rows are skipped.
pub fn var_map<'a>(lists: impl IntoIterator<Item = &'a [Kv]>) -> VarMap {
    let mut map = VarMap::new();
    for list in lists {
        for kv in list {
            if kv.enabled && !kv.key.is_empty() {
                map.insert(kv.key.clone(), kv.value.clone());
            }
        }
    }
    map
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.' || c == '-'
}

/// Letters, digits, `_`, `.` and `-`, after an optional `$` that marks a
/// variable Reqlo fills in itself, such as `$iteration`.
fn is_name(text: &str) -> bool {
    text.strip_prefix('$').unwrap_or(text).chars().all(is_name_char)
}

/// The run's pass, counted from 1: 1 outside the Runner.
pub const ITERATION: &str = "$iteration";

/// Variables made up afresh at each use, under the names Postman gives them.
pub const DYNAMIC: &[&str] = &["$guid", "$randomUUID", "$timestamp", "$isoTimestamp", "$randomInt"];

/// A fresh value for one of [`DYNAMIC`]: a v4 UUID, Unix seconds, an ISO
/// 8601 UTC time, or a whole number from 0 to 1000.
pub fn dynamic(name: &str) -> Option<String> {
    let now = crate::model::now_ms();
    Some(match name {
        "$guid" | "$randomUUID" => uuid::Uuid::new_v4().to_string(),
        "$timestamp" => now.div_euclid(1000).to_string(),
        "$isoTimestamp" => crate::har_export::iso_time(now),
        "$randomInt" => (u128::from_le_bytes(*uuid::Uuid::new_v4().as_bytes()) % 1001).to_string(),
        _ => return None,
    })
}

/// Finds each `{{ name }}` in `input`: (start, end, name).
fn placeholders(input: &str) -> Vec<(usize, usize, &str)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(open) = input[from..].find("{{").map(|i| i + from) {
        let Some(close) = input[open + 2..].find("}}").map(|i| i + open + 2) else { break };
        let name = input[open + 2..close].trim();
        if !name.is_empty() && name != "$" && is_name(name) {
            found.push((open, close + 2, name));
            from = close + 2;
        } else {
            from = open + 2;
        }
    }
    found
}

/// The `{{name` being typed at byte `cursor`, for completing it: where the
/// name starts and what of it is typed so far. None once the braces are
/// closed or the text since them can't be a name.
pub fn partial_name_at(input: &str, cursor: usize) -> Option<(usize, &str)> {
    let before = input.get(..cursor)?;
    let open = before.rfind("{{")?;
    if before.rfind("}}").is_some_and(|close| close > open) {
        return None;
    }
    let partial = &before[open + 2..];
    is_name(partial).then_some((open + 2, partial))
}

/// Every variable name referenced in `input`.
pub fn referenced_names(input: &str) -> Vec<String> {
    placeholders(input).into_iter().map(|(_, _, name)| name.to_owned()).collect()
}

/// Substitutes `{{VAR}}`. A variable with no value becomes an empty string
/// (half-substituted output would be worse) and its name goes into `misses`,
/// so the UI can say which ones silently vanished.
pub fn resolve(input: &str, vars: &VarMap, misses: &mut BTreeSet<String>) -> String {
    let spots = placeholders(input);
    if spots.is_empty() {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut last = 0;
    for (start, end, name) in spots {
        out.push_str(&input[last..start]);
        match vars.get(name).cloned().or_else(|| dynamic(name)) {
            Some(value) => out.push_str(&value),
            None => {
                misses.insert(name.to_owned());
            }
        }
        last = end;
    }
    out.push_str(&input[last..]);
    out
}

fn has_scheme(url: &str) -> bool {
    let Some(i) = url.find("://") else { return false };
    let scheme = &url[..i];
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-' | '_'))
}

fn is_loopback(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    };
    matches!(name.to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]")
}

/// Adds a scheme to a bare host, as Postman and Insomnia do: http for
/// loopback (a local dev server rarely speaks TLS), https for anything with a
/// dot. Requires "://" for an existing scheme, so `localhost:8080` isn't read
/// as scheme "localhost".
pub fn normalize_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() || has_scheme(trimmed) || trimmed.starts_with('/') {
        return trimmed.to_owned();
    }
    let host = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    if is_loopback(host) {
        format!("http://{trimmed}")
    } else if host.contains('.') {
        format!("https://{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// Variables whose absence left the URL without a host: `{{baseUrl}}/users`
/// with no `baseUrl` is just `/users`, which has nowhere to go.
pub fn missing_host_variables(template_url: &str, resolved_url: &str, unresolved: &BTreeSet<String>) -> Vec<String> {
    if unresolved.is_empty() || has_scheme(resolved_url) {
        return Vec::new();
    }
    let in_url: BTreeSet<String> = referenced_names(template_url).into_iter().collect();
    unresolved.iter().filter(|name| in_url.contains(*name)).cloned().collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn dollar_names_are_reqlos_own() {
        let vars: VarMap = [(ITERATION.to_string(), "3".to_string())].into();
        let mut misses = BTreeSet::new();
        assert_eq!(resolve("user-{{$iteration}} {{$}} {{a$b}}", &vars, &mut misses), "user-3 {{$}} {{a$b}}");
        assert!(misses.is_empty());
        assert_eq!(partial_name_at("x {{$it", 7), Some((4, "$it")));
    }

    #[test]
    fn dynamic_variables_are_fresh_at_each_use() {
        let mut misses = BTreeSet::new();
        let out =
            resolve("{{$guid}} {{$guid}} {{$timestamp}} {{$isoTimestamp}} {{$randomInt}}", &VarMap::new(), &mut misses);
        assert!(misses.is_empty());
        let parts: Vec<&str> = out.split(' ').collect();
        assert_eq!(parts[0].len(), 36);
        assert_ne!(parts[0], parts[1]);
        assert!(parts[2].parse::<i64>().unwrap() > 1_700_000_000);
        assert!(parts[3].ends_with('Z') && parts[3].len() == 24, "{}", parts[3]);
        assert!(parts[4].parse::<u32>().unwrap() <= 1000);
        // A variable of the same name wins.
        let vars: VarMap = [("$guid".to_string(), "mine".to_string())].into();
        assert_eq!(resolve("{{$guid}}", &vars, &mut misses), "mine");
        assert_eq!(resolve("{{$nope}}", &vars, &mut misses), "");
        assert!(misses.contains("$nope"));
    }

    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> VarMap {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn substitutes_and_records_misses() {
        let mut misses = BTreeSet::new();
        let out = resolve(
            "{{base}}/users/{{ id }}?t={{token}}",
            &vars(&[("base", "https://x.io"), ("id", "7")]),
            &mut misses,
        );
        assert_eq!(out, "https://x.io/users/7?t=");
        assert_eq!(misses.into_iter().collect::<Vec<_>>(), ["token"]);
    }

    #[test]
    fn leaves_things_that_are_not_placeholders() {
        let mut misses = BTreeSet::new();
        assert_eq!(resolve("{{ }} {{a b}} {x} {{", &VarMap::new(), &mut misses), "{{ }} {{a b}} {x} {{");
        assert!(misses.is_empty());
        assert_eq!(resolve("{{{{v}}}}", &vars(&[("v", "1")]), &mut misses), "{{1}}");
    }

    #[test]
    fn later_lists_win_and_disabled_rows_are_skipped() {
        let globals = vec![Kv::new("host", "global"), Kv::new("only", "g")];
        let mut off = Kv::new("only", "off");
        off.enabled = false;
        let env = vec![Kv::new("host", "env"), off];
        let map = var_map([globals.as_slice(), env.as_slice()]);
        assert_eq!(map["host"], "env");
        assert_eq!(map["only"], "g");
    }

    #[test]
    fn normalizes_bare_hosts() {
        assert_eq!(normalize_url("api.example.com/todos"), "https://api.example.com/todos");
        assert_eq!(normalize_url("localhost:8080/x"), "http://localhost:8080/x");
        assert_eq!(normalize_url("127.0.0.1"), "http://127.0.0.1");
        assert_eq!(normalize_url("  https://a.b  "), "https://a.b");
        assert_eq!(normalize_url("/relative"), "/relative");
        assert_eq!(normalize_url("intranet"), "intranet");
    }

    #[test]
    fn reports_variables_that_took_the_host_with_them() {
        let unresolved: BTreeSet<String> = ["baseUrl".to_string(), "token".to_string()].into();
        assert_eq!(missing_host_variables("{{baseUrl}}/users", "/users", &unresolved), ["baseUrl"]);
        assert!(missing_host_variables("{{baseUrl}}/users", "https://x/users", &unresolved).is_empty());
    }
}

#[cfg(test)]
mod partial_name_tests {
    use super::partial_name_at;

    #[test]
    fn finds_the_name_being_typed() {
        assert_eq!(partial_name_at("{{base", 6), Some((2, "base")));
        assert_eq!(partial_name_at("https://{{", 10), Some((10, "")));
        assert_eq!(partial_name_at("{{a}}/{{b.c-d", 13), Some((8, "b.c-d")));
        // The caret mid-name completes only what is before it.
        assert_eq!(partial_name_at("{{host}}", 4), Some((2, "ho")));
    }

    #[test]
    fn stops_once_closed_or_not_a_name() {
        assert_eq!(partial_name_at("{{host}}/x", 10), None);
        assert_eq!(partial_name_at("{{a b", 5), None);
        assert_eq!(partial_name_at("plain", 5), None);
        assert_eq!(partial_name_at("{{é", 3), None);
    }
}
