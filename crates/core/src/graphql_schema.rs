//! A GraphQL endpoint's schema, read from an introspection answer, and the
//! field suggestions it gives at a point in a query.

use std::collections::HashMap;

use serde_json::Value;

/// The standard introspection query, trimmed to what completion uses.
pub const INTROSPECTION_QUERY: &str = "query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types {
      kind
      name
      description
      fields(includeDeprecated: true) {
        name
        description
        isDeprecated
        args { name type { ...TypeRef } }
        type { ...TypeRef }
      }
    }
  }
}

fragment TypeRef on __Type {
  kind
  name
  ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } } } } }
}";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Field {
    pub name: String,
    /// As GraphQL writes it: `[User!]!`.
    pub type_label: String,
    /// The named type under any lists and non-nulls.
    pub type_name: String,
    pub description: String,
    pub deprecated: bool,
    /// `id: ID!` for each argument.
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Type {
    pub kind: String,
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Schema {
    pub query: Option<String>,
    pub mutation: Option<String>,
    pub subscription: Option<String>,
    pub types: HashMap<String, Type>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub label: String,
    pub detail: String,
    pub documentation: String,
}

fn type_label(t: &Value) -> String {
    match t.get("kind").and_then(Value::as_str) {
        Some("NON_NULL") => format!("{}!", type_label(t.get("ofType").unwrap_or(&Value::Null))),
        Some("LIST") => format!("[{}]", type_label(t.get("ofType").unwrap_or(&Value::Null))),
        _ => t.get("name").and_then(Value::as_str).unwrap_or("?").to_owned(),
    }
}

fn named(t: &Value) -> String {
    match t.get("ofType").filter(|o| !o.is_null()) {
        Some(inner) => named(inner),
        None => t.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

impl Schema {
    /// Reads an introspection response body, with the reason when it isn't one.
    pub fn from_response(body: &str) -> Result<Self, String> {
        let parsed: Value = serde_json::from_str(body).map_err(|_| "The response wasn't valid JSON.".to_owned())?;
        let Some(schema) = parsed.get("data").and_then(|d| d.get("__schema")).filter(|s| s.is_object()) else {
            let messages: Vec<&str> = parsed
                .get("errors")
                .and_then(Value::as_array)
                .map(|errors| errors.iter().filter_map(|e| e.get("message").and_then(Value::as_str)).collect())
                .unwrap_or_default();
            return Err(if messages.is_empty() {
                "The response doesn't look like a GraphQL introspection result.".into()
            } else {
                format!("The server rejected introspection: {}", messages.join("; "))
            });
        };
        let root = |key: &str| schema.get(key).map(|t| str_of(t, "name")).filter(|n| !n.is_empty()).map(String::from);
        let types = schema
            .get("types")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|t| {
                let fields = t
                    .get("fields")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                    .iter()
                    .map(|f| {
                        let ty = f.get("type").unwrap_or(&Value::Null);
                        Field {
                            name: str_of(f, "name").into(),
                            type_label: type_label(ty),
                            type_name: named(ty),
                            description: str_of(f, "description").into(),
                            deprecated: f.get("isDeprecated").and_then(Value::as_bool).unwrap_or(false),
                            args: f
                                .get("args")
                                .and_then(Value::as_array)
                                .map(Vec::as_slice)
                                .unwrap_or_default()
                                .iter()
                                .map(|a| {
                                    format!(
                                        "{}: {}",
                                        str_of(a, "name"),
                                        type_label(a.get("type").unwrap_or(&Value::Null))
                                    )
                                })
                                .collect(),
                        }
                    })
                    .collect();
                let name = str_of(t, "name").to_owned();
                (name.clone(), Type { kind: str_of(t, "kind").into(), name, fields })
            })
            .collect();
        Ok(Self {
            query: root("queryType"),
            mutation: root("mutationType"),
            subscription: root("subscriptionType"),
            types,
        })
    }

    /// Types a person declares, leaving out the `__` introspection ones.
    pub fn user_type_count(&self) -> usize {
        self.types.keys().filter(|n| !n.starts_with("__")).count()
    }

    fn field_type(&self, parent: &str, field: &str) -> Option<String> {
        self.types.get(parent)?.fields.iter().find(|f| f.name == field).map(|f| f.type_name.clone())
    }

    /// What can be typed at `cursor` (a byte offset), and where the word
    /// being typed starts.
    pub fn complete(&self, text: &str, cursor: usize) -> (usize, Vec<Suggestion>) {
        let cursor = cursor.min(text.len());
        let before = &text[..cursor];
        let start = before.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(0, |i| i + 1);
        let prefix = &before[start..];
        let context = scan(&before[..start]);
        if context.in_args {
            return (start, Vec::new());
        }
        let matches = |name: &str| prefix.is_empty() || name.to_lowercase().starts_with(&prefix.to_lowercase());

        if context.after_on {
            let mut out: Vec<Suggestion> = self
                .types
                .values()
                .filter(|t| matches!(t.kind.as_str(), "OBJECT" | "INTERFACE" | "UNION") && !t.name.starts_with("__"))
                .filter(|t| matches(&t.name))
                .map(|t| Suggestion {
                    label: t.name.clone(),
                    detail: t.kind.to_lowercase(),
                    documentation: String::new(),
                })
                .collect();
            out.sort_by(|a, b| a.label.cmp(&b.label));
            return (start, out);
        }

        // Walk the selection sets down to the one the cursor is in.
        let mut current: Option<String> = None;
        for (i, frame) in context.stack.iter().enumerate() {
            current = match frame {
                Frame::Root(op) => match op.as_str() {
                    "mutation" => self.mutation.clone(),
                    "subscription" => self.subscription.clone(),
                    _ => self.query.clone(),
                },
                Frame::On(t) => Some(t.clone()),
                Frame::Field(f) if i > 0 => current.as_deref().and_then(|p| self.field_type(p, f)),
                Frame::Field(_) => None,
            };
        }
        if context.stack.is_empty() {
            let out = ["query", "mutation", "subscription", "fragment"]
                .into_iter()
                .filter(|k| matches(k))
                .map(|k| Suggestion { label: k.into(), detail: "keyword".into(), documentation: String::new() })
                .collect();
            return (start, out);
        }
        let Some(ty) = current.and_then(|name| self.types.get(&name)) else { return (start, Vec::new()) };
        let mut out: Vec<Suggestion> = ty
            .fields
            .iter()
            .filter(|f| matches(&f.name))
            .map(|f| {
                let args = if f.args.is_empty() { String::new() } else { format!("({})", f.args.join(", ")) };
                let mut documentation = f.description.clone();
                if f.deprecated {
                    documentation = format!("Deprecated. {documentation}").trim().to_owned();
                }
                Suggestion { label: f.name.clone(), detail: format!("{args}: {}", f.type_label), documentation }
            })
            .collect();
        if matches("__typename") && prefix.starts_with('_') {
            out.push(Suggestion {
                label: "__typename".into(),
                detail: ": String!".into(),
                documentation: String::new(),
            });
        }
        (start, out)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Frame {
    /// An operation's top selection set: query, mutation or subscription.
    Root(String),
    /// `... on Type {` or `fragment X on Type {`.
    On(String),
    /// `field {`.
    Field(String),
}

#[derive(Debug, Default)]
struct Context {
    stack: Vec<Frame>,
    in_args: bool,
    after_on: bool,
}

/// The open selection sets before the cursor, skipping strings, comments,
/// arguments and directives.
fn scan(text: &str) -> Context {
    let mut stack = Vec::new();
    // Words since the last brace, for what the next `{` opens.
    let mut words: Vec<String> = Vec::new();
    let mut parens = 0usize;
    let mut chars = text.char_indices().peekable();
    let mut directive = false;
    while let Some((i, c)) = chars.next() {
        match c {
            '#' => {
                for (_, c) in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                let block = text[i..].starts_with("\"\"\"");
                if block {
                    chars.next();
                    chars.next();
                    let rest = &text[i + 3..];
                    let end = rest.find("\"\"\"").map(|e| i + 3 + e + 3).unwrap_or(text.len());
                    while chars.peek().is_some_and(|(j, _)| *j < end) {
                        chars.next();
                    }
                } else {
                    let mut escaped = false;
                    for (_, c) in chars.by_ref() {
                        match c {
                            '\\' if !escaped => escaped = true,
                            '"' if !escaped => break,
                            _ => escaped = false,
                        }
                    }
                }
            }
            '(' => parens += 1,
            ')' => parens = parens.saturating_sub(1),
            _ if parens > 0 => {}
            '@' => directive = true,
            '{' => {
                let frame = if words.len() >= 2 && words[words.len() - 2] == "on" {
                    Frame::On(words[words.len() - 1].clone())
                } else if stack.is_empty() {
                    Frame::Root(words.first().cloned().unwrap_or_else(|| "query".into()))
                } else {
                    Frame::Field(words.last().cloned().unwrap_or_default())
                };
                stack.push(frame);
                words.clear();
            }
            '}' => {
                stack.pop();
                words.clear();
            }
            c if c.is_alphabetic() || c == '_' => {
                let mut end = i + c.len_utf8();
                while let Some((j, n)) = chars.peek().copied() {
                    if n.is_alphanumeric() || n == '_' {
                        end = j + n.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                if directive {
                    directive = false;
                } else {
                    words.push(text[i..end].to_owned());
                }
            }
            _ => {}
        }
    }
    let after_on = parens == 0 && words.last().is_some_and(|w| w == "on");
    Context { stack, in_args: parens > 0, after_on }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"data": {"__schema": {
      "queryType": {"name": "Query"}, "mutationType": {"name": "Mutation"}, "subscriptionType": null,
      "types": [
        {"kind": "OBJECT", "name": "Query", "fields": [
          {"name": "user", "description": "One user", "args": [{"name": "id", "type": {"kind": "NON_NULL", "name": null, "ofType": {"kind": "SCALAR", "name": "ID"}}}],
           "type": {"kind": "OBJECT", "name": "User", "ofType": null}},
          {"name": "users", "args": [], "type": {"kind": "NON_NULL", "name": null, "ofType": {"kind": "LIST", "name": null, "ofType": {"kind": "OBJECT", "name": "User"}}}}
        ]},
        {"kind": "OBJECT", "name": "Mutation", "fields": [{"name": "ban", "args": [], "type": {"kind": "SCALAR", "name": "Boolean"}}]},
        {"kind": "OBJECT", "name": "User", "fields": [
          {"name": "id", "args": [], "type": {"kind": "SCALAR", "name": "ID"}},
          {"name": "name", "args": [], "isDeprecated": true, "type": {"kind": "SCALAR", "name": "String"}},
          {"name": "friends", "args": [], "type": {"kind": "LIST", "name": null, "ofType": {"kind": "OBJECT", "name": "User"}}}
        ]},
        {"kind": "INTERFACE", "name": "Node", "fields": [{"name": "id", "args": [], "type": {"kind": "SCALAR", "name": "ID"}}]},
        {"kind": "SCALAR", "name": "ID"},
        {"kind": "OBJECT", "name": "__Type", "fields": []}
      ]}}}"#;

    fn labels(schema: &Schema, text: &str) -> Vec<String> {
        let (_, list) = schema.complete(text, text.len());
        list.into_iter().map(|s| s.label).collect()
    }

    #[test]
    fn reads_the_schema() {
        let s = Schema::from_response(ANSWER).unwrap();
        assert_eq!(s.query.as_deref(), Some("Query"));
        assert_eq!(s.subscription, None);
        assert_eq!(s.user_type_count(), 5);
        let users = &s.types["Query"].fields[1];
        assert_eq!(users.type_label, "[User]!");
        assert_eq!(users.type_name, "User");
        assert_eq!(s.types["Query"].fields[0].args, ["id: ID!"]);
    }

    #[test]
    fn explains_what_isnt_a_schema() {
        assert_eq!(Schema::from_response("<html>").unwrap_err(), "The response wasn't valid JSON.");
        assert_eq!(
            Schema::from_response(r#"{"errors": [{"message": "introspection is disabled"}]}"#).unwrap_err(),
            "The server rejected introspection: introspection is disabled"
        );
        assert!(Schema::from_response(r#"{"data": {}}"#).unwrap_err().contains("doesn't look like"));
    }

    #[test]
    fn suggests_fields_of_the_selection_set() {
        let s = Schema::from_response(ANSWER).unwrap();
        assert_eq!(labels(&s, ""), ["query", "mutation", "subscription", "fragment"]);
        assert_eq!(labels(&s, "{ "), ["user", "users"]);
        assert_eq!(labels(&s, "query Q($id: ID!) { user(id: $id) { "), ["id", "name", "friends"]);
        assert_eq!(labels(&s, "{ user(id: \"{ x\") { friends { na"), ["name"]);
        assert_eq!(labels(&s, "{ a: users @include(if: true) { fr"), ["friends"]);
        assert_eq!(labels(&s, "mutation { "), ["ban"]);
        assert_eq!(labels(&s, "{ users { id } us"), ["user", "users"]);
        assert_eq!(labels(&s, "{ user(id: 1, "), Vec::<String>::new());
        assert_eq!(labels(&s, "# { \n{ users { ... on "), ["Mutation", "Node", "Query", "User"]);
        assert_eq!(labels(&s, "fragment F on Node { "), ["id"]);
        assert_eq!(labels(&s, "{ users { __"), ["__typename"]);
        let (start, list) = s.complete("{ user { na", 11);
        assert_eq!(start, 9);
        assert_eq!(list[0].detail, ": String");
        assert_eq!(list[0].documentation, "Deprecated.");
        let (_, list) = s.complete("{ us", 4);
        assert_eq!(list[0].detail, "(id: ID!): User");
    }
}
