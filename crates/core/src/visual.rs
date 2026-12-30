//! What a post-response script asks to have drawn from the response: a
//! table or a chart Reqlo draws itself, or a page from a Handlebars-style
//! template, as Postman's `pm.visualizer.set` builds one.

use serde_json::Value;

use crate::json_table;

/// The most rows or points kept: a chart of ten thousand bars says nothing.
const MAX_ROWS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartKind {
    Bar,
    Line,
    Pie,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Visual {
    Table {
        title: String,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Chart {
        kind: ChartKind,
        title: String,
        points: Vec<(String, f64)>,
    },
    /// A page built from `template` and `data`, opened in the browser.
    Html {
        template: String,
        data: Value,
    },
}

/// What the script recorded, as the harness hands it back.
pub fn from_script(recorded: &Value) -> Result<Option<Visual>, String> {
    let Some(kind) = recorded.get("kind").and_then(Value::as_str) else { return Ok(None) };
    let options = recorded.get("options").cloned().unwrap_or(Value::Null);
    let title = options.get("title").and_then(Value::as_str).unwrap_or_default().to_owned();
    let rows = recorded.get("rows").unwrap_or(&Value::Null);
    match kind {
        "html" => Ok(Some(Visual::Html {
            template: recorded.get("template").and_then(Value::as_str).unwrap_or_default().to_owned(),
            data: recorded.get("data").cloned().unwrap_or(Value::Null),
        })),
        "table" => table(rows, &options, title).map(Some),
        "bar" | "line" | "pie" => {
            let kind = match kind {
                "bar" => ChartKind::Bar,
                "line" => ChartKind::Line,
                _ => ChartKind::Pie,
            };
            chart(rows, &options, kind, title).map(Some)
        }
        "unserializable" => Err("What the script gave to draw can't be turned into JSON.".into()),
        other => Err(format!("visualize: unknown kind \"{other}\"")),
    }
}

fn table(rows: &Value, options: &Value, title: String) -> Result<Visual, String> {
    let rows = match rows {
        // One object is one row.
        Value::Object(_) => Value::Array(vec![rows.clone()]),
        other => other.clone(),
    };
    let Some(table) = json_table::from_value(&rows) else {
        return Err("visualize.table() takes an array of objects or of plain values".into());
    };
    let wanted: Option<Vec<String>> = options
        .get("columns")
        .and_then(Value::as_array)
        .map(|c| c.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect());
    let picks: Vec<usize> = match &wanted {
        Some(names) => names.iter().filter_map(|n| table.columns.iter().position(|c| c == n)).collect(),
        None => (0..table.columns.len()).collect(),
    };
    if picks.is_empty() {
        return Err("visualize.table(): none of the columns asked for are in the rows".into());
    }
    Ok(Visual::Table {
        title,
        columns: picks.iter().map(|&i| table.columns[i].clone()).collect(),
        rows: table
            .rows
            .iter()
            .take(MAX_ROWS)
            .map(|row| picks.iter().map(|&i| row[i].text().to_owned()).collect())
            .collect(),
    })
}

fn chart(rows: &Value, options: &Value, kind: ChartKind, title: String) -> Result<Visual, String> {
    let name = match kind {
        ChartKind::Bar => "bar",
        ChartKind::Line => "line",
        ChartKind::Pie => "pie",
    };
    let number = |v: &Value| match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    };
    let label = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let points: Vec<(String, f64)> = match rows {
        // {"GET": 12, "POST": 3}
        Value::Object(map) => map.iter().filter_map(|(k, v)| Some((k.clone(), number(v)?))).collect(),
        Value::Array(items) if items.iter().all(|v| number(v).is_some()) => {
            items.iter().enumerate().map(|(i, v)| ((i + 1).to_string(), number(v).unwrap_or(0.))).collect()
        }
        Value::Array(items) => {
            let x = options.get("x").and_then(Value::as_str);
            let y = options.get("y").and_then(Value::as_str);
            let (Some(x), Some(y)) = (x, y) else {
                return Err(format!(
                    "visualize.{name}(rows, {{ x: \"name\", y: \"count\" }}): say which field labels a point and which \
                     gives its value"
                ));
            };
            let points: Vec<(String, f64)> =
                items.iter().filter_map(|item| Some((label(item.get(x)?), number(item.get(y)?)?))).collect();
            if points.is_empty() && !items.is_empty() {
                return Err(format!("visualize.{name}(): no row has both \"{x}\" and a number in \"{y}\""));
            }
            points
        }
        _ => return Err(format!("visualize.{name}() takes an array of rows or an object of numbers")),
    };
    Ok(Visual::Chart { kind, title, points: points.into_iter().take(MAX_ROWS).collect() })
}

/// The page `pm.visualizer.set(template, data)` describes: the template
/// filled from `data`, with `pm.getData` defined for its scripts.
pub fn page(template: &str, data: &Value) -> String {
    let body = render(template, data);
    let json = serde_json::to_string(data).unwrap_or_else(|_| "null".into()).replace("</", "<\\/");
    let shim = format!("<script>window.pm = {{ getData: function (cb) {{ cb(null, {json}); }} }};</script>",);
    let lower = body.to_ascii_lowercase();
    if let Some(at) = lower.find("<head>") {
        let at = at + "<head>".len();
        format!("{}{shim}{}", &body[..at], &body[at..])
    } else if lower.contains("<html") {
        format!("{shim}{body}")
    } else {
        format!("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">{shim}</head><body>\n{body}\n</body></html>\n")
    }
}

// A Handlebars subset: {{path}}, {{{path}}}, {{#each}}, {{#if}}, {{#unless}},
// {{#with}}, {{else}}, {{this}}, {{@index}}, {{@key}}, {{../path}}.

enum Node {
    Text(String),
    Value { path: String, raw: bool },
    Block { helper: String, path: String, body: Vec<Node>, otherwise: Vec<Node> },
}

/// Fills `template` from `data`. A tag it can't read is left as written.
pub fn render(template: &str, data: &Value) -> String {
    let mut tokens = tokenize(template).into_iter().peekable();
    let nodes = parse(&mut tokens, None).0;
    let mut out = String::new();
    let mut scope = vec![Frame { value: data.clone(), index: None, key: None }];
    emit(&nodes, &mut scope, &mut out);
    out
}

enum Token {
    Text(String),
    Tag { inner: String, raw: bool },
}

fn tokenize(template: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(at) = rest.find("{{") {
        if at > 0 {
            out.push(Token::Text(rest[..at].to_owned()));
        }
        let after = &rest[at..];
        let (raw, open, close) = if after.starts_with("{{{") { (true, 3, "}}}") } else { (false, 2, "}}") };
        let Some(end) = after[open..].find(close) else {
            out.push(Token::Text(after.to_owned()));
            return out;
        };
        let inner = after[open..open + end].trim().to_owned();
        // A comment is dropped.
        if !inner.starts_with('!') {
            out.push(Token::Tag { inner, raw });
        }
        rest = &after[open + end + close.len()..];
    }
    if !rest.is_empty() {
        out.push(Token::Text(rest.to_owned()));
    }
    out
}

/// Nodes up to the `{{/name}}` that closes `closing`, and those after an
/// `{{else}}`.
fn parse(tokens: &mut std::iter::Peekable<std::vec::IntoIter<Token>>, closing: Option<&str>) -> (Vec<Node>, Vec<Node>) {
    let (mut body, mut otherwise, mut in_else) = (Vec::new(), Vec::new(), false);
    while let Some(token) = tokens.next() {
        let node = match token {
            Token::Text(t) => Node::Text(t),
            Token::Tag { inner, raw } => {
                if let Some(name) = inner.strip_prefix('/') {
                    if closing == Some(name.trim()) {
                        break;
                    }
                    Node::Text(format!("{{{{{inner}}}}}"))
                } else if inner == "else" && closing.is_some() {
                    in_else = true;
                    continue;
                } else if let Some(open) = inner.strip_prefix('#') {
                    let mut words = open.split_whitespace();
                    let helper = words.next().unwrap_or_default().to_owned();
                    let path = words.next().unwrap_or("this").to_owned();
                    let (b, o) = parse(tokens, Some(&helper));
                    Node::Block { helper, path, body: b, otherwise: o }
                } else {
                    Node::Value { path: inner, raw }
                }
            }
        };
        if in_else { otherwise.push(node) } else { body.push(node) }
    }
    (body, otherwise)
}

struct Frame {
    value: Value,
    index: Option<usize>,
    key: Option<String>,
}

fn lookup(scope: &[Frame], path: &str) -> Value {
    let mut depth = scope.len() - 1;
    let mut path = path.trim();
    while let Some(rest) = path.strip_prefix("../") {
        depth = depth.saturating_sub(1);
        path = rest;
    }
    let frame = &scope[depth];
    match path {
        "this" | "." | "" => return frame.value.clone(),
        "@index" => return frame.index.map_or(Value::Null, Value::from),
        "@key" => return frame.key.clone().map_or(Value::Null, Value::String),
        _ => {}
    }
    let path = path.strip_prefix("this.").unwrap_or(path);
    let walk = |start: &Value| -> Option<Value> {
        let mut at = start;
        for part in path.split('.') {
            at = match at {
                Value::Array(items) => items.get(part.parse::<usize>().ok()?)?,
                other => other.get(part)?,
            };
        }
        Some(at.clone())
    };
    // Like Mustache, a name not in this frame is looked for further out.
    (0..=depth).rev().find_map(|d| walk(&scope[d].value)).unwrap_or(Value::Null)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(_) => true,
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

fn emit(nodes: &[Node], scope: &mut Vec<Frame>, out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(t) => out.push_str(t),
            Node::Value { path, raw } => {
                let text = text_of(&lookup(scope, path));
                out.push_str(&if *raw { text } else { escape(&text) });
            }
            Node::Block { helper, path, body, otherwise } => {
                let value = lookup(scope, path);
                match helper.as_str() {
                    "each" => {
                        let items: Vec<(Option<String>, Value)> = match &value {
                            Value::Array(a) => a.iter().map(|v| (None, v.clone())).collect(),
                            Value::Object(o) => o.iter().map(|(k, v)| (Some(k.clone()), v.clone())).collect(),
                            _ => Vec::new(),
                        };
                        if items.is_empty() {
                            emit(otherwise, scope, out);
                        }
                        for (index, (key, value)) in items.into_iter().enumerate() {
                            scope.push(Frame { value, index: Some(index), key });
                            emit(body, scope, out);
                            scope.pop();
                        }
                    }
                    "if" | "unless" => {
                        let yes = truthy(&value) == (helper == "if");
                        emit(if yes { body } else { otherwise }, scope, out);
                    }
                    "with" if truthy(&value) => {
                        scope.push(Frame { value, index: None, key: None });
                        emit(body, scope, out);
                        scope.pop();
                    }
                    "with" => emit(otherwise, scope, out),
                    _ => emit(body, scope, out),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_what_the_script_recorded() {
        let rows = json!([{"name": "a", "n": 3, "x": 1}, {"name": "b", "n": "4"}, {"name": "c"}]);
        let bar = from_script(&json!({"kind": "bar", "rows": rows, "options": {"x": "name", "y": "n"}})).unwrap();
        assert_eq!(
            bar,
            Some(Visual::Chart {
                kind: ChartKind::Bar,
                title: String::new(),
                points: vec![("a".into(), 3.), ("b".into(), 4.)]
            })
        );
        let pie = from_script(&json!({"kind": "pie", "rows": {"GET": 2, "POST": 1}})).unwrap();
        assert!(matches!(pie, Some(Visual::Chart { kind: ChartKind::Pie, ref points, .. }) if points.len() == 2));
        assert!(from_script(&json!({"kind": "line", "rows": rows})).unwrap_err().contains("x: \"name\""));

        let table = from_script(&json!({"kind": "table", "rows": rows, "options": {"columns": ["n", "name"]}}));
        let Ok(Some(Visual::Table { columns, rows, .. })) = table else { panic!() };
        assert_eq!(columns, ["n", "name"]);
        assert_eq!(rows[1], ["4", "b"]);
        assert_eq!(rows[2], ["", "c"]);
        assert_eq!(from_script(&json!(null)), Ok(None));
    }

    #[test]
    fn fills_a_template() {
        let data =
            json!({"title": "Users <all>", "users": [{"name": "Ann", "admin": true}, {"name": "Bob"}], "none": []});
        let template = "<h1>{{title}}</h1>{{{title}}}<ul>{{#each users}}<li>{{@index}} {{name}}\
                        {{#if admin}} (admin){{else}} -{{/if}} of {{../title}}</li>{{/each}}</ul>\
                        {{#each none}}x{{else}}empty{{/each}}{{! a note }}{{#with users.1}}{{name}}{{/with}}";
        assert_eq!(
            render(template, &data),
            "<h1>Users &lt;all&gt;</h1>Users <all><ul><li>0 Ann (admin) of Users &lt;all&gt;</li>\
             <li>1 Bob - of Users &lt;all&gt;</li></ul>emptyBob"
        );
        let page = page("<html><head></head><body>{{n}}</body></html>", &json!({"n": "</script>"}));
        assert!(page.contains("<head><script>window.pm"));
        assert!(page.contains("<\\/script>"));
        assert!(page.contains("<body>&lt;/script&gt;</body>"));
        assert!(super::page("<p>{{n}}</p>", &json!({"n": 1})).starts_with("<!DOCTYPE html>"));
    }
}
