//! A JSON array as a table: an array of objects gets a column per key, an
//! array of plain values one "value" column.

use std::cmp::Ordering;

use serde_json::Value;

/// Longest a nested object or array is shown in a cell.
const MAX_CELL: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    /// The key isn't in this row's object.
    Missing,
    Null,
    Text(String),
    Number(f64, String),
    Bool(bool),
    /// An object or array, as compact JSON.
    Nested(String),
}

impl Cell {
    fn from_value(value: &Value) -> Self {
        match value {
            Value::Null => Cell::Null,
            Value::Bool(b) => Cell::Bool(*b),
            Value::Number(n) => Cell::Number(n.as_f64().unwrap_or(f64::NAN), n.to_string()),
            Value::String(s) => Cell::Text(s.clone()),
            nested => {
                let mut text = nested.to_string();
                if let Some((at, _)) = text.char_indices().nth(MAX_CELL) {
                    text.truncate(at);
                    text.push('…');
                }
                Cell::Nested(text)
            }
        }
    }

    /// The cell as shown and copied.
    pub fn text(&self) -> &str {
        match self {
            Cell::Missing => "",
            Cell::Null => "null",
            Cell::Text(s) | Cell::Number(_, s) | Cell::Nested(s) => s,
            Cell::Bool(true) => "true",
            Cell::Bool(false) => "false",
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Cell::Number(..) => 0,
            Cell::Text(_) => 1,
            Cell::Bool(_) => 2,
            Cell::Nested(_) => 3,
            Cell::Null => 4,
            Cell::Missing => 5,
        }
    }

    /// Numbers by value, then text, booleans and nested values; empty cells
    /// last.
    pub fn compare(&self, other: &Cell) -> Ordering {
        match (self, other) {
            (Cell::Number(a, _), Cell::Number(b, _)) => a.total_cmp(b),
            (Cell::Text(a), Cell::Text(b)) => a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)),
            (Cell::Bool(a), Cell::Bool(b)) => a.cmp(b),
            (Cell::Nested(a), Cell::Nested(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

/// The table `value` makes, or `None` when it isn't a non-empty array of
/// objects or of plain values.
pub fn from_value(value: &Value) -> Option<Table> {
    let items = value.as_array().filter(|a| !a.is_empty())?;
    if items.iter().all(Value::is_object) {
        let mut columns: Vec<String> = Vec::new();
        for item in items {
            for key in item.as_object()?.keys() {
                if !columns.contains(key) {
                    columns.push(key.clone());
                }
            }
        }
        if columns.is_empty() {
            return None;
        }
        let rows = items
            .iter()
            .map(|item| columns.iter().map(|c| item.get(c).map_or(Cell::Missing, Cell::from_value)).collect())
            .collect();
        return Some(Table { columns, rows });
    }
    if items.iter().any(|v| v.is_object() || v.is_array()) {
        return None;
    }
    Some(Table { columns: vec!["value".into()], rows: items.iter().map(|v| vec![Cell::from_value(v)]).collect() })
}

impl Table {
    /// Row indexes in the order column `column` sorts them; equal rows keep
    /// their order.
    pub fn order(&self, column: usize, descending: bool) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.rows.len()).collect();
        order.sort_by(|&a, &b| {
            let (x, y) = (&self.rows[a][column], &self.rows[b][column]);
            let ord = x.compare(y);
            // Empty cells stay last either way.
            let empty = |c: &Cell| matches!(c, Cell::Missing | Cell::Null);
            if descending && !empty(x) && !empty(y) { ord.reverse() } else { ord }
        });
        order
    }

    /// The table as CSV, rows in `order`.
    pub fn to_csv(&self, order: &[usize]) -> String {
        let mut out = String::new();
        let line = |cells: &mut dyn Iterator<Item = &str>, out: &mut String| {
            let parts: Vec<String> = cells.map(csv_field).collect();
            out.push_str(&parts.join(","));
            out.push_str("\r\n");
        };
        line(&mut self.columns.iter().map(String::as_str), &mut out);
        for &ix in order {
            line(
                &mut self.rows[ix].iter().map(|c| match c {
                    Cell::Null => "",
                    other => other.text(),
                }),
                &mut out,
            );
        }
        out
    }
}

fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn objects_get_a_column_per_key() {
        let v = json!([
            {"id": 2, "name": "Bob", "tags": ["a"]},
            {"id": 10, "name": "ann", "admin": true},
            {"id": 1, "name": null}
        ]);
        let t = from_value(&v).unwrap();
        assert_eq!(t.columns, ["id", "name", "tags", "admin"]);
        assert_eq!(t.rows[0][2], Cell::Nested(r#"["a"]"#.into()));
        assert_eq!(t.rows[1][2], Cell::Missing);
        // Numbers sort by value, not as text.
        assert_eq!(t.order(0, false), [2, 0, 1]);
        assert_eq!(t.order(0, true), [1, 0, 2]);
        // Text ignores case; null stays last either way.
        assert_eq!(t.order(1, false), [1, 0, 2]);
        assert_eq!(t.order(1, true), [0, 1, 2]);
    }

    #[test]
    fn plain_values_and_what_isnt_a_table() {
        let t = from_value(&json!(["x", 1, null])).unwrap();
        assert_eq!(t.columns, ["value"]);
        assert_eq!(t.rows.len(), 3);
        assert!(from_value(&json!([])).is_none());
        assert!(from_value(&json!({"a": 1})).is_none());
        assert!(from_value(&json!([{"a": 1}, 2])).is_none());
        assert!(from_value(&json!([{}])).is_none());
    }

    #[test]
    fn csv_quotes_what_needs_it() {
        let t = from_value(&json!([{"a": "x,y", "b": "say \"hi\""}, {"a": null, "b": "line\nbreak"}])).unwrap();
        assert_eq!(t.to_csv(&[0, 1]), "a,b\r\n\"x,y\",\"say \"\"hi\"\"\"\r\n,\"line\nbreak\"\r\n");
    }
}
