//! Grouping, searching and labelling history entries.

use crate::model::{HistoryEntry, Millis};

const DAY_MS: Millis = 24 * 60 * 60 * 1000;

/// Which outcomes to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    /// 2xx and 3xx.
    Success,
    /// Anything not ok: network errors, 4xx and 5xx.
    Error,
}

impl StatusFilter {
    pub const ALL: [StatusFilter; 3] = [StatusFilter::All, StatusFilter::Success, StatusFilter::Error];

    pub fn label(self) -> &'static str {
        match self {
            StatusFilter::All => "All",
            StatusFilter::Success => "Success",
            StatusFilter::Error => "Errors",
        }
    }

    fn matches(self, entry: &HistoryEntry) -> bool {
        match self {
            StatusFilter::All => true,
            StatusFilter::Success => entry.status.is_some_and(|s| (200..400).contains(&s)),
            StatusFilter::Error => !entry.ok,
        }
    }
}

/// How well `query` matches `text`: substring matches rank first (earlier is
/// better), then in-order character matches; `None` when it doesn't match.
pub fn fuzzy_score(query: &str, text: &str) -> Option<f64> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(1.0);
    }
    let text = text.to_lowercase();
    if let Some(at) = text.find(&query) {
        return Some(1000.0 - text[..at].chars().count() as f64);
    }
    let wanted: Vec<char> = query.chars().collect();
    let (mut qi, mut score, mut run) = (0usize, 0.0f64, 0u32);
    for c in text.chars() {
        if qi == wanted.len() {
            break;
        }
        if c == wanted[qi] {
            qi += 1;
            run += 1;
            score += 8.0 + f64::from(run) * 4.0;
        } else {
            run = 0;
            score -= 0.2;
        }
    }
    (qi == wanted.len()).then_some(score)
}

/// Entries matching the filter, best match first when there's a query,
/// otherwise in their stored (newest first) order.
pub fn filter<'a>(entries: &'a [HistoryEntry], query: &str, status: StatusFilter) -> Vec<&'a HistoryEntry> {
    let base = entries.iter().filter(|e| status.matches(e));
    if query.trim().is_empty() {
        return base.collect();
    }
    let mut scored: Vec<(f64, &HistoryEntry)> =
        base.filter_map(|e| fuzzy_score(query, &search_text(e)).map(|s| (s, e))).collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.executed_at.cmp(&a.1.executed_at)));
    scored.into_iter().map(|(_, e)| e).collect()
}

/// What a search looks through; entries from older builds may lack it.
fn search_text(entry: &HistoryEntry) -> String {
    if !entry.search_text.is_empty() {
        return entry.search_text.clone();
    }
    let url = entry.resolved_url.as_deref().unwrap_or(&entry.url);
    format!("{} {} {} {}", entry.method.as_str(), entry.request_name, url, entry.status.unwrap_or(0))
}

/// Pinned first, then Today / Yesterday / Last 7 days / Older. `today_start`
/// is local midnight, so the day boundaries follow the user's clock.
pub fn group<'a>(
    entries: &[&'a HistoryEntry],
    today_start: Millis,
    now: Millis,
) -> Vec<(&'static str, Vec<&'a HistoryEntry>)> {
    let mut groups: [(&'static str, Vec<&HistoryEntry>); 5] =
        [("Pinned", vec![]), ("Today", vec![]), ("Yesterday", vec![]), ("Last 7 days", vec![]), ("Older", vec![])];
    for &e in entries {
        let slot = if e.pinned {
            0
        } else if e.executed_at >= today_start {
            1
        } else if e.executed_at >= today_start - DAY_MS {
            2
        } else if e.executed_at >= now - 7 * DAY_MS {
            3
        } else {
            4
        };
        groups[slot].1.push(e);
    }
    groups.into_iter().filter(|(_, items)| !items.is_empty()).collect()
}

/// How long ago something happened, rounded to the largest unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ago {
    JustNow,
    Minutes(i64),
    Hours(i64),
    Days(i64),
}

pub fn ago(at: Millis, now: Millis) -> Ago {
    let minutes = ((now - at) as f64 / 60_000.0).round() as i64;
    if minutes < 1 {
        return Ago::JustNow;
    }
    if minutes < 60 {
        return Ago::Minutes(minutes);
    }
    let hours = (minutes as f64 / 60.0).round() as i64;
    if hours < 24 {
        return Ago::Hours(hours);
    }
    Ago::Days((hours as f64 / 24.0).round() as i64)
}

/// "Just now", "5m ago", "3h ago", "2d ago".
pub fn relative_time(at: Millis, now: Millis) -> String {
    match ago(at, now) {
        Ago::JustNow => "Just now".into(),
        Ago::Minutes(n) => format!("{n}m ago"),
        Ago::Hours(n) => format!("{n}h ago"),
        Ago::Days(n) => format!("{n}d ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HttpMethod;

    fn entry(name: &str, at: Millis, status: Option<u16>, pinned: bool) -> HistoryEntry {
        HistoryEntry {
            id: name.into(),
            request_name: name.into(),
            method: HttpMethod::Get,
            url: format!("https://api.test/{name}"),
            executed_at: at,
            status,
            ok: status.is_some_and(|s| s < 400),
            pinned,
            ..HistoryEntry::default()
        }
    }

    #[test]
    fn fuzzy_prefers_substrings_and_rejects_misses() {
        let sub = fuzzy_score("users", "GET list users").unwrap();
        let spread = fuzzy_score("lsu", "GET list users").unwrap();
        assert!(sub > spread);
        assert!(fuzzy_score("zzz", "GET list users").is_none());
        assert_eq!(fuzzy_score("  ", "anything"), Some(1.0));
        // Case-insensitive and Unicode-safe.
        assert!(fuzzy_score("ÉTÉ", "résumé été").is_some());
    }

    #[test]
    fn filters_by_status_and_query() {
        let entries = vec![
            entry("users", 3, Some(200), false),
            entry("orders", 2, Some(500), false),
            entry("login", 1, None, false),
        ];
        let names = |v: Vec<&HistoryEntry>| v.iter().map(|e| e.request_name.clone()).collect::<Vec<_>>();
        assert_eq!(names(filter(&entries, "", StatusFilter::All)), ["users", "orders", "login"]);
        assert_eq!(names(filter(&entries, "", StatusFilter::Success)), ["users"]);
        assert_eq!(names(filter(&entries, "", StatusFilter::Error)), ["orders", "login"]);
        assert_eq!(names(filter(&entries, "ord", StatusFilter::All)), ["orders"]);
    }

    #[test]
    fn groups_by_day_with_pinned_first() {
        let today = 100 * DAY_MS;
        let now = today + 10 * 3_600_000;
        let entries = [
            entry("now", now - 1000, Some(200), false),
            entry("pin", today - 30 * DAY_MS, Some(200), true),
            entry("yday", today - 3_600_000, Some(200), false),
            entry("week", today - 3 * DAY_MS, Some(200), false),
            entry("old", today - 20 * DAY_MS, Some(200), false),
        ];
        let refs: Vec<&HistoryEntry> = entries.iter().collect();
        let groups = group(&refs, today, now);
        let labels: Vec<_> = groups.iter().map(|(l, items)| (*l, items[0].request_name.as_str())).collect();
        assert_eq!(
            labels,
            [("Pinned", "pin"), ("Today", "now"), ("Yesterday", "yday"), ("Last 7 days", "week"), ("Older", "old")]
        );
    }

    #[test]
    fn relative_times() {
        let now = 10 * DAY_MS;
        assert_eq!(relative_time(now - 10_000, now), "Just now");
        assert_eq!(relative_time(now - 5 * 60_000, now), "5m ago");
        assert_eq!(relative_time(now - 3 * 3_600_000, now), "3h ago");
        assert_eq!(relative_time(now - 2 * DAY_MS, now), "2d ago");
    }
}
