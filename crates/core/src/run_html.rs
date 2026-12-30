//! A run as one self-contained HTML page, to attach to a CI job or send to
//! someone: the totals, a bar of how it went, then each request with its
//! status, time and every check. A button narrows it to the failures.

use std::fmt::Write as _;

use crate::docs_html::esc;
use crate::model::Millis;
use crate::runner::{Entry, counts, failure};

/// The report, as HTML, for a run that finished at `finished_at` (0: unsaid).
pub fn report_html(title: &str, finished_at: Millis, entries: &[Entry]) -> String {
    let when = if finished_at > 0 {
        let iso = crate::har_export::iso_time(finished_at);
        format!("{} UTC", iso.get(..16).unwrap_or(&iso).replace('T', " "))
    } else {
        String::new()
    };
    let (passed, failed, not_run) = counts(entries);
    let total = entries.len();
    let total_ms: u64 = entries.iter().filter_map(|e| e.outcome).map(|(r, _)| r.duration_ms).sum();
    let (checks_passed, checks) =
        entries.iter().filter_map(|e| e.outcome).map(|(r, _)| r.checks()).fold((0, 0), |(a, b), (p, t)| (a + p, b + t));
    let verdict = if failed > 0 {
        ("err", if failed == 1 { "1 request failed".to_owned() } else { format!("{failed} requests failed") })
    } else if not_run > 0 {
        ("skip", format!("{not_run} not run"))
    } else {
        ("ok", "Everything passed".to_owned())
    };
    let share = |n: usize| if total == 0 { 0.0 } else { n as f64 * 100.0 / total as f64 };

    let mut rows = String::new();
    for e in entries {
        rows.push_str(&row(e));
    }
    let title_html = esc(if title.trim().is_empty() { "Run" } else { title.trim() });
    let when_html = if when.is_empty() { String::new() } else { format!(" · {}", esc(&when)) };
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="Reqlo">
<title>{title_html}: {verdict_text}</title>
<style>{STYLE}</style>
</head>
<body>
<main>
<header>
  <h1>{title_html}</h1>
  <p class="muted"><span class="verdict {verdict_class}">{verdict_text}</span>{when_html}</p>
</header>
<div class="cards">
  <div><b>{total}</b><span>requests</span></div>
  <div class="ok"><b>{passed}</b><span>passed</span></div>
  <div class="err"><b>{failed}</b><span>failed</span></div>
  <div class="skip"><b>{not_run}</b><span>not run</span></div>
  <div><b>{checks_passed}/{checks}</b><span>checks held</span></div>
  <div><b>{time}</b><span>total time</span></div>
</div>
<div class="bar" aria-hidden="true"><i class="ok" style="width:{p_ok:.2}%"></i><i class="err" style="width:{p_err:.2}%"></i><i class="skip" style="width:{p_skip:.2}%"></i></div>
<div class="filters"><button class="on" data-f="all">All</button><button data-f="failed">Failed only</button></div>
<table>
<thead><tr><th></th><th>Request</th><th>Status</th><th class="num">Time</th><th class="num">Checks</th></tr></thead>
<tbody>{rows}</tbody>
</table>
<p id="none" class="muted" hidden>No failures.</p>
<footer class="muted">Made with Reqlo.</footer>
</main>
<script>{SCRIPT}</script>
</body>
</html>
"#,
        verdict_class = verdict.0,
        verdict_text = verdict.1,
        time = duration(total_ms),
        p_ok = share(passed),
        p_err = share(failed),
        p_skip = share(not_run),
    )
}

fn row(e: &Entry) -> String {
    let name = if e.name.trim().is_empty() { "Untitled request" } else { e.name.trim() };
    let iteration = e.iteration.map(|n| format!("<span class=\"muted\">#{n}</span> ")).unwrap_or_default();
    let method = format!("<span class=\"m\">{}</span>", esc(e.method));
    let Some((r, ok)) = e.outcome else {
        return format!(
            "<tr class=\"skip\"><td><span class=\"dot skip\" title=\"Not run\"></span></td>\
             <td>{iteration}{method}{}</td><td class=\"muted\">not run</td><td></td><td></td></tr>",
            esc(name)
        );
    };
    let class = if ok { "ok" } else { "err" };
    let status = match r.status {
        Some(s) => format!("<span class=\"code s{}\">{s}</span> {}", s / 100, esc(&r.status_text)),
        None => "<span class=\"muted\">no response</span>".into(),
    };
    let (held, all) = r.checks();
    let checks = if all == 0 { String::new() } else { format!("{held}/{all}") };

    let mut detail = String::new();
    if !ok {
        let _ = write!(detail, "<p class=\"problem\">{}</p>", esc(&failure(r)));
    }
    let lines: Vec<(bool, String)> = r
        .assertions
        .iter()
        .map(|a| (a.passed, esc(&a.message)))
        .chain(r.tests.iter().map(|t| {
            let text =
                if t.message.is_empty() { esc(&t.name) } else { format!("{}: {}", esc(&t.name), esc(&t.message)) };
            (t.passed, text)
        }))
        .collect();
    if !lines.is_empty() {
        detail.push_str("<ul class=\"checks\">");
        for (passed, text) in lines {
            let (c, mark) = if passed { ("ok", "✓") } else { ("err", "✗") };
            let _ = write!(detail, "<li class=\"{c}\"><span>{mark}</span>{text}</li>");
        }
        detail.push_str("</ul>");
    }
    if let Some(note) = &r.note {
        let _ = write!(detail, "<p class=\"muted\">{}</p>", esc(note));
    }
    let open = if detail.is_empty() { "" } else { " has" };
    let mut out = format!(
        "<tr class=\"{class}{open}\"><td><span class=\"dot {class}\"></span></td><td>{iteration}{method}{}</td>\
         <td>{status}</td><td class=\"num\">{}</td><td class=\"num\">{checks}</td></tr>",
        esc(name),
        match (r.status.is_some(), r.attempts) {
            (true, 0 | 1) => duration(r.duration_ms),
            (true, n) => format!("{} <span class=\"muted\">· {n} tries</span>", duration(r.duration_ms)),
            (false, 0 | 1) => String::new(),
            (false, n) => format!("<span class=\"muted\">{n} tries</span>"),
        },
    );
    if !detail.is_empty() {
        let _ = write!(out, "<tr class=\"detail {class}\"><td></td><td colspan=\"4\">{detail}</td></tr>");
    }
    out
}

fn duration(ms: u64) -> String {
    if ms < 1000 { format!("{ms} ms") } else { format!("{:.2} s", ms as f64 / 1000.0) }
}

const STYLE: &str = r##"
:root{--bg:#fff;--fg:#1d1d1f;--muted:#6e6e73;--line:#e5e5ea;--soft:#f5f5f7;--ok:#16a34a;--err:#dc2626;--skip:#a1a1aa}
@media (prefers-color-scheme:dark){:root{--bg:#141416;--fg:#ececf1;--muted:#9a9aa3;--line:#2c2c31;--soft:#1c1c20;--ok:#22c55e;--err:#f87171;--skip:#71717a}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
main{max-width:1040px;margin:0 auto;padding:32px 28px 64px}
h1{font-size:28px;margin:0 0 4px}
.muted{color:var(--muted)}
.verdict{font-weight:600}.verdict.ok{color:var(--ok)}.verdict.err{color:var(--err)}.verdict.skip{color:var(--muted)}
.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(130px,1fr));gap:10px;margin:22px 0 14px}
.cards div{background:var(--soft);border:1px solid var(--line);border-radius:10px;padding:12px 14px}
.cards b{display:block;font-size:22px;font-variant-numeric:tabular-nums}
.cards span{color:var(--muted);font-size:13px}
.cards .ok b{color:var(--ok)}.cards .err b{color:var(--err)}.cards .skip b{color:var(--muted)}
.bar{display:flex;height:8px;border-radius:4px;overflow:hidden;background:var(--line);margin-bottom:22px}
.bar i.ok{background:var(--ok)}.bar i.err{background:var(--err)}.bar i.skip{background:var(--skip)}
.filters{display:flex;gap:6px;margin-bottom:8px}
.filters button{font:inherit;font-size:13px;padding:5px 12px;border-radius:999px;border:1px solid var(--line);background:var(--bg);color:var(--fg);cursor:pointer}
.filters button.on{background:var(--fg);color:var(--bg);border-color:var(--fg)}
table{border-collapse:collapse;width:100%;font-size:14px}
th{text-align:left;font-weight:600;color:var(--muted);font-size:13px;padding:8px 10px;border-bottom:1px solid var(--line)}
td{padding:8px 10px;border-bottom:1px solid var(--line);vertical-align:top}
tr.has{border-bottom:0}tr.has td{border-bottom:0}
tr.detail td{padding-top:0}
.num{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}
.dot{display:inline-block;width:9px;height:9px;border-radius:50%;margin-top:6px}
.dot.ok{background:var(--ok)}.dot.err{background:var(--err)}.dot.skip{background:var(--skip)}
.m{font:600 11px ui-monospace,SFMono-Regular,Menlo,monospace;padding:2px 6px;border-radius:5px;background:var(--line);margin-right:8px}
.code{font:600 13px ui-monospace,SFMono-Regular,Menlo,monospace}
.code.s2{color:var(--ok)}.code.s4,.code.s5{color:var(--err)}
.problem{color:var(--err);margin:0 0 4px}
.checks{list-style:none;margin:0;padding:0;font-size:13px}
.checks li{display:flex;gap:8px}.checks li span{width:12px;flex:none}
.checks .ok span{color:var(--ok)}.checks .err{color:var(--err)}
tr.skip td{color:var(--muted)}
footer{margin-top:40px;font-size:13px}
[hidden]{display:none!important}
"##;

const SCRIPT: &str = r##"
(function(){
  var buttons=[].slice.call(document.querySelectorAll('.filters button'));
  var rows=[].slice.call(document.querySelectorAll('tbody tr'));
  var none=document.getElementById('none');
  buttons.forEach(function(b){b.addEventListener('click',function(){
    buttons.forEach(function(x){x.classList.toggle('on',x===b)});
    var failed=b.dataset.f==='failed',shown=0;
    rows.forEach(function(r){var hide=failed&&!r.classList.contains('err');r.hidden=hide;if(!hide)shown++;});
    none.hidden=!failed||shown>0;
  });});
})();
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Outcome;
    use crate::runner::Result;
    use crate::script::TestResult;

    #[test]
    fn shows_totals_rows_and_checks() {
        let ok = Result {
            status: Some(200),
            status_text: "OK".into(),
            ok: true,
            duration_ms: 120,
            tests: vec![TestResult { name: "has <id>".into(), passed: true, message: String::new() }],
            ..Result::default()
        };
        let bad = Result {
            status: Some(500),
            status_text: "Internal Server Error".into(),
            duration_ms: 1500,
            assertions: vec![Outcome {
                rule_id: "r".into(),
                passed: false,
                message: "Status is 500, expected 200".into(),
            }],
            ..Result::default()
        };
        let entries = [
            Entry { name: "List", method: "GET", iteration: Some(1), outcome: Some((&ok, true)) },
            Entry { name: "Make", method: "POST", iteration: Some(1), outcome: Some((&bad, false)) },
            Entry { name: "", method: "GET", iteration: Some(2), outcome: None },
        ];
        let html = report_html("Shop & co", 1_798_597_421_000, &entries);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<title>Shop &amp; co: 1 request failed</title>"), "{html}");
        assert!(html.contains("<b>3</b><span>requests</span>"));
        assert!(html.contains("<b>1/2</b><span>checks held</span>"));
        assert!(html.contains("<b>1.62 s</b><span>total time</span>"));
        assert!(html.contains("<span class=\"code s5\">500</span> Internal Server Error"));
        assert!(html.contains("<p class=\"problem\">Status is 500, expected 200</p>"));
        assert!(html.contains("<li class=\"ok\"><span>✓</span>has &lt;id&gt;</li>"));
        assert!(html.contains("Untitled request</td><td class=\"muted\">not run"));
        assert!(html.contains("width:33.33%"));
        assert!(html.contains(" · 2026-12-30 02:23 UTC"), "{html}");
    }

    #[test]
    fn says_when_all_passed() {
        let ok = Result { status: Some(204), ok: true, duration_ms: 5, ..Result::default() };
        let html =
            report_html("", 0, &[Entry { name: "x", method: "GET", iteration: None, outcome: Some((&ok, true)) }]);
        assert!(html.contains("<title>Run: Everything passed</title>"));
        assert!(html.contains("<b>5 ms</b>"));
    }
}
