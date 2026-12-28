//! History as HAR 1.2. A HAR logs requests that happened, with the
//! responses they got, so it is built from history, not from a collection,
//! which would mean inventing responses.

use serde_json::{Value, json};

use crate::model::{BodyType, HistoryEntry, HttpMethod, Kv, Millis};

/// HAR's own "not known": the raw byte counts on the wire aren't kept.
const UNKNOWN_SIZE: i64 = -1;

/// The log, oldest entry first, as a capture would have it.
pub fn build(entries: &[HistoryEntry], app_version: &str) -> Value {
    let mut sorted: Vec<&HistoryEntry> = entries.iter().collect();
    sorted.sort_by_key(|e| e.executed_at);
    json!({
        "log": {
            "version": "1.2",
            "creator": {"name": "reqlo", "version": app_version},
            "entries": sorted.into_iter().map(entry).collect::<Vec<_>>(),
        }
    })
}

fn entry(e: &HistoryEntry) -> Value {
    let snap = &e.snapshot;
    let post = post_data(e);
    let time = e.duration_ms.round() as i64;
    let mut request = json!({
        "method": e.method.as_str(),
        "url": e.resolved_url.as_deref().unwrap_or(&e.url),
        "httpVersion": "HTTP/1.1",
        "cookies": [],
        "headers": name_values(&snap.headers),
        "queryString": name_values(&snap.query_params),
        "headersSize": UNKNOWN_SIZE,
        "bodySize": post.as_ref().map_or(0, |(_, text)| text.len()),
    });
    if let Some((mime, text)) = post {
        request["postData"] = json!({"mimeType": mime, "text": text});
    }
    let mut content = json!({
        "size": e.size_bytes,
        "mimeType": if e.response_content_type.is_empty() { "application/octet-stream" } else { &e.response_content_type },
    });
    // Left out rather than passed off as whole: history clips big bodies.
    if !e.response_body_truncated {
        content["text"] = json!(e.response_body);
    }
    json!({
        "startedDateTime": iso_time(e.executed_at),
        "time": time,
        "request": request,
        "response": {
            // A send that reached no server has no status; HAR spells it 0.
            "status": e.status.unwrap_or(0),
            "statusText": if e.status.is_none() { e.error_message.as_deref().unwrap_or("Failed") } else { "" },
            "httpVersion": "HTTP/1.1",
            "cookies": [],
            "headers": e.response_headers.iter().map(|(name, value)| json!({"name": name, "value": value})).collect::<Vec<_>>(),
            "content": content,
            "redirectURL": "",
            "headersSize": UNKNOWN_SIZE,
            "bodySize": e.size_bytes,
        },
        "cache": {},
        "timings": {"send": 0, "wait": time, "receive": 0},
    })
}

fn post_data(e: &HistoryEntry) -> Option<(&'static str, String)> {
    if matches!(e.method, HttpMethod::Get | HttpMethod::Head) {
        return None;
    }
    let d = &e.snapshot.body_drafts;
    match e.snapshot.body_type {
        BodyType::Json => Some(("application/json", d.json.clone())),
        BodyType::Xml => Some(("application/xml", d.xml.clone())),
        BodyType::Raw => Some(("text/plain", d.raw.clone())),
        BodyType::UrlEncoded => {
            let mut form = form_urlencoded::Serializer::new(String::new());
            for row in d.url_encoded.iter().filter(|r| r.enabled && !r.key.trim().is_empty()) {
                form.append_pair(&row.key, &row.value);
            }
            Some(("application/x-www-form-urlencoded", form.finish()))
        }
        BodyType::Graphql => {
            Some(("application/json", json!({"query": d.graphql.query, "variables": d.graphql.variables}).to_string()))
        }
        // Files a HAR can't hold, or nothing at all.
        _ => None,
    }
}

fn name_values(rows: &[Kv]) -> Vec<Value> {
    rows.iter()
        .filter(|r| r.enabled && !r.key.trim().is_empty())
        .map(|r| json!({"name": r.key, "value": r.value}))
        .collect()
}

/// Milliseconds since the epoch as `2026-01-02T03:04:05.678Z`.
pub fn iso_time(ms: Millis) -> String {
    let (days, rem) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = civil_from_days(days);
    let (h, min, s, milli) = (rem / 3_600_000, rem / 60_000 % 60, rem / 1000 % 60, rem % 1000);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}.{milli:03}Z")
}

/// Howard Hinnant's days-to-date, for the proleptic Gregorian calendar.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RequestSnapshot;

    fn sent(at: Millis, method: HttpMethod, body_type: BodyType) -> HistoryEntry {
        let mut snapshot = RequestSnapshot { method, body_type, ..RequestSnapshot::default() };
        snapshot.headers = vec![Kv::new("Accept", "*/*"), Kv { enabled: false, ..Kv::new("X-Off", "1") }];
        snapshot.body_drafts.json = "{\"a\":1}".into();
        snapshot.body_drafts.url_encoded = vec![Kv::new("q", "a b"), Kv::new("n", "1")];
        HistoryEntry {
            method,
            url: "{{base}}/x".into(),
            resolved_url: Some("https://api.shop/x".into()),
            status: Some(200),
            duration_ms: 12.4,
            size_bytes: 2,
            executed_at: at,
            response_content_type: "application/json".into(),
            response_body: "{}".into(),
            snapshot,
            ..HistoryEntry::default()
        }
    }

    #[test]
    fn logs_history_oldest_first() {
        let mut failed = sent(2_000, HttpMethod::Get, BodyType::Json);
        failed.status = None;
        failed.error_message = Some("Connection refused".into());
        failed.response_body_truncated = true;
        let entries =
            [failed, sent(1_000, HttpMethod::Post, BodyType::Json), sent(3_000, HttpMethod::Put, BodyType::UrlEncoded)];
        let log = build(&entries, "9.9.9");
        let list = log["log"]["entries"].as_array().unwrap();
        assert_eq!(log["log"]["creator"]["version"], "9.9.9");
        assert_eq!(list[0]["startedDateTime"], "1970-01-01T00:00:01.000Z");
        assert_eq!(list[0]["request"]["url"], "https://api.shop/x");
        assert_eq!(list[0]["request"]["postData"]["text"], "{\"a\":1}");
        assert_eq!(list[0]["request"]["headers"].as_array().unwrap().len(), 1);
        assert_eq!(list[0]["time"], 12);
        assert_eq!(list[0]["response"]["content"]["text"], "{}");

        let get = &list[1];
        assert!(get["request"].get("postData").is_none());
        assert_eq!(get["response"]["status"], 0);
        assert_eq!(get["response"]["statusText"], "Connection refused");
        assert!(get["response"]["content"].get("text").is_none());

        assert_eq!(list[2]["request"]["postData"]["text"], "q=a+b&n=1");
    }

    #[test]
    fn formats_times_as_iso() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_time(1_798_423_297_590), "2026-12-28T02:01:37.590Z");
        assert_eq!(iso_time(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }
}
