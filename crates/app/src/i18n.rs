//! The language the app speaks. Text lives in `locales/<code>.yml`, one
//! file per language with the same keys as `en.yml`; code asks for it with
//! `t!("section.key")`, or `t!("key", name = value)` for `%{name}` in it.
//! A key a language hasn't translated yet shows in English.
//!
//! To add a language: copy `locales/en.yml` to `locales/<code>.yml`,
//! translate the values, and add the code and its own name to `LANGUAGES`.

use reqlo_store::Store;
use rust_i18n::t;

/// The languages there is a file for, by code, each named in itself.
pub const LANGUAGES: &[(&str, &str)] = &[("en", "English"), ("vi", "Tiếng Việt")];

/// The store setting with the picked language; none means follow the system.
pub const SETTING: &str = "language";

/// The language the user picked, None for the system's.
pub fn picked(store: &Store) -> Option<String> {
    store.setting(SETTING).ok().flatten().filter(|code| LANGUAGES.iter().any(|(c, _)| c == code))
}

/// Starts the app in the picked language, or the system's when there is a
/// file for it, else English.
pub fn init(store: &Store) {
    rust_i18n::set_locale(&resolve(picked(store).as_deref(), sys_locale::get_locales()));
}

/// Picks `code`, or follows the system for None, and switches to it.
pub fn pick(store: &Store, code: Option<&str>) {
    let _ = store.set_setting(SETTING, code);
    rust_i18n::set_locale(&resolve(code, sys_locale::get_locales()));
}

/// `picked`, else the first of the system's languages there is a file for:
/// `vi-VN` and `vi_VN.UTF-8` both mean `vi`.
fn resolve(picked: Option<&str>, system: impl IntoIterator<Item = String>) -> String {
    if let Some(code) = picked {
        return code.to_owned();
    }
    system
        .into_iter()
        .find_map(|tag| {
            let base = tag.split(['-', '_', '.']).next().unwrap_or("").to_ascii_lowercase();
            LANGUAGES.iter().find(|(c, _)| *c == base).map(|(c, _)| (*c).to_owned())
        })
        .unwrap_or_else(|| "en".into())
}

/// `key.one` for 1 and `key.other` for any other `n`, with `%{n}` filled in:
/// for "1 request" against "3 requests".
pub fn plural(key: &str, n: usize) -> String {
    let form = if n == 1 { "one" } else { "other" };
    let text = crate::_rust_i18n_translate(&rust_i18n::locale(), &format!("{key}.{form}")).into_owned();
    text.replace("%{n}", &n.to_string())
}

/// "Just now", "5m ago" and so on, in the picked language.
pub fn ago(at: reqlo_core::model::Millis, now: reqlo_core::model::Millis) -> String {
    use reqlo_core::history::Ago;
    match reqlo_core::history::ago(at, now) {
        Ago::JustNow => t!("time.just_now").into_owned(),
        Ago::Minutes(n) => t!("time.minutes", n = n).into_owned(),
        Ago::Hours(n) => t!("time.hours", n = n).into_owned(),
        Ago::Days(n) => t!("time.days", n = n).into_owned(),
    }
}

/// The history list's day headings, which core names in English.
pub fn day_group(label: &str) -> String {
    match label {
        "Pinned" => t!("time.pinned").into_owned(),
        "Today" => t!("time.today").into_owned(),
        "Yesterday" => t!("time.yesterday").into_owned(),
        "Last 7 days" => t!("time.week").into_owned(),
        "Older" => t!("time.older").into_owned(),
        other => other.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn messages(locale: &str) -> BTreeMap<String, String> {
        crate::_rust_i18n_backend()
            .messages_for_locale(locale)
            .unwrap_or_default()
            .into_iter()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.match_indices("%{").filter_map(|(i, _)| text[i + 2..].split_once('}').map(|(name, _)| name)).collect()
    }

    /// Every key the code asks for, with `t!("…")`, `plural("…")` or as a `"keys.…"` name.
    fn keys_in_code() -> BTreeSet<String> {
        fn walk(dir: &std::path::Path, out: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    // The shortcut names are kept as keys and looked up where they show.
                    for (i, _) in text.match_indices("\"keys.") {
                        let Some((key, _)) = text[i + 1..].split_once('"') else { continue };
                        if key.len() > "keys.".len()
                            && key.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c == '.')
                        {
                            out.insert(key.to_owned());
                        }
                    }
                    for (start, suffixes) in [("t!(\"", &[""][..]), ("plural(\"", &[".one", ".other"][..])] {
                        for (i, _) in text.match_indices(start) {
                            // `format!(` ends in `t!(` too.
                            if text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                                continue;
                            }
                            let rest = &text[i + start.len()..];
                            let Some((key, _)) = rest.split_once('"') else { continue };
                            // The doc comments' examples aren't keys.
                            if key.contains('.') && !key.contains(' ') && key != "section.key" {
                                out.extend(suffixes.iter().map(|s| format!("{key}{s}")));
                            }
                        }
                    }
                }
            }
        }
        let mut out = BTreeSet::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
        out
    }

    #[test]
    fn english_has_every_key_the_code_asks_for() {
        let en = messages("en");
        let asked = keys_in_code();
        assert!(
            ["settings.title", "restore.requests.other", "keys.new_request"].iter().all(|k| asked.contains(*k)),
            "{asked:?}"
        );
        let missing: Vec<String> = asked.into_iter().filter(|k| !en.contains_key(k)).collect();
        assert!(missing.is_empty(), "not in locales/en.yml: {missing:?}");
    }

    #[test]
    fn translations_match_english() {
        let en = messages("en");
        for (code, _) in LANGUAGES.iter().filter(|(c, _)| *c != "en") {
            for (key, text) in messages(code) {
                let Some(english) = en.get(&key) else { panic!("locales/{code}.yml has {key}, which en.yml doesn't") };
                assert_eq!(placeholders(&text), placeholders(english), "{code}: {key} fills in other values");
            }
        }
    }

    #[test]
    fn follows_the_system_when_nothing_is_picked() {
        let system = |tags: &[&str]| tags.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        assert_eq!(resolve(None, system(&["vi-VN", "en-US"])), "vi");
        assert_eq!(resolve(None, system(&["fr_FR.UTF-8", "vi"])), "vi");
        assert_eq!(resolve(None, system(&["de-DE"])), "en");
        assert_eq!(resolve(Some("en"), system(&["vi-VN"])), "en");
    }
}
