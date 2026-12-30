//! Bodies too large for the text editor: JSON re-indented without parsing
//! it into values, the rows a viewer draws one screenful of at a time, and
//! finding text in them.

/// JSON indented by two spaces, written as it is read: a 100 MB body takes
/// about as much memory as the text it becomes, not the gigabyte its values
/// would. `None` when `text` is not an object or array whose brackets
/// balance, so it is shown as it came.
pub fn pretty_json(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let start = b.iter().position(|c| !c.is_ascii_whitespace())?;
    if !matches!(b[start], b'{' | b'[') {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() + text.len() / 2);
    let mut stack: Vec<u8> = Vec::new();
    let newline = |out: &mut Vec<u8>, depth: usize| {
        out.push(b'\n');
        out.resize(out.len() + depth * 2, b' ');
    };
    let mut i = start;
    while i < b.len() {
        let c = b[i];
        match c {
            b'"' => {
                let from = i;
                i += 1;
                loop {
                    match b.get(i)? {
                        b'\\' => i += 2,
                        b'"' => break,
                        _ => i += 1,
                    }
                }
                out.extend_from_slice(b.get(from..=i)?);
            }
            b'{' | b'[' => {
                let close = if c == b'{' { b'}' } else { b']' };
                let next = b[i + 1..].iter().position(|c| !c.is_ascii_whitespace()).map(|n| i + 1 + n);
                if let Some(n) = next.filter(|&n| b[n] == close) {
                    out.extend_from_slice(&[c, close]);
                    i = n;
                } else {
                    stack.push(close);
                    out.push(c);
                    newline(&mut out, stack.len());
                }
            }
            b'}' | b']' => {
                if stack.pop()? != c {
                    return None;
                }
                newline(&mut out, stack.len());
                out.push(c);
            }
            b',' => {
                out.push(b',');
                newline(&mut out, stack.len());
            }
            b':' => out.extend_from_slice(b": "),
            c if c.is_ascii_whitespace() => {}
            c => out.push(c),
        }
        i += 1;
        if stack.is_empty() {
            break;
        }
    }
    if !stack.is_empty() || b[i.min(b.len())..].iter().any(|c| !c.is_ascii_whitespace()) {
        return None;
    }
    // Only whole characters were copied: the cuts are all at ASCII.
    String::from_utf8(out).ok()
}

/// Where each drawn row of a text starts: a line, or the part of a line
/// past `columns` characters, so every row is one screen line tall.
pub struct Rows {
    starts: Vec<u32>,
    /// The line each row belongs to, from 0.
    lines: Vec<u32>,
    pub columns: usize,
}

impl Rows {
    pub fn new(text: &str, columns: usize) -> Self {
        let columns = columns.max(8);
        let mut starts = Vec::with_capacity(text.len() / 40 + 1);
        let mut lines = Vec::with_capacity(text.len() / 40 + 1);
        let mut at = 0;
        for (line, piece) in text.split('\n').enumerate() {
            let line = line as u32;
            if piece.len() <= columns {
                starts.push(at as u32);
                lines.push(line);
            } else {
                let mut row = 0;
                for (n, (i, _)) in piece.char_indices().enumerate() {
                    if n % columns == 0 {
                        starts.push((at + i) as u32);
                        lines.push(line);
                        row += 1;
                    }
                }
                debug_assert!(row > 0);
            }
            at += piece.len() + 1;
        }
        Self { starts, lines, columns }
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// The text of row `i`, without its line break.
    pub fn row<'a>(&self, text: &'a str, i: usize) -> &'a str {
        let start = self.starts[i] as usize;
        let end = self.starts.get(i + 1).map_or(text.len(), |&e| e as usize);
        let row = &text[start..end];
        row.strip_suffix('\n').unwrap_or(row)
    }

    /// Where row `i` starts in the text.
    pub fn start(&self, i: usize) -> usize {
        self.starts[i] as usize
    }

    /// The line row `i` is part of, from 0; `None` for a row that carries
    /// on the line above it.
    pub fn line(&self, i: usize) -> Option<usize> {
        let line = self.lines[i];
        (i == 0 || self.lines[i - 1] != line).then_some(line as usize)
    }

    /// How many lines the text has.
    pub fn line_count(&self) -> usize {
        self.lines.last().map_or(0, |&l| l as usize + 1)
    }

    /// The row the text at byte `offset` is drawn in.
    pub fn row_of(&self, offset: usize) -> usize {
        self.starts.partition_point(|&s| s as usize <= offset).saturating_sub(1)
    }
}

/// Where `needle` is in `text`, ignoring the case of ASCII letters, from the
/// start: at most `limit` places, each a byte offset.
pub fn find(text: &str, needle: &str, limit: usize) -> Vec<usize> {
    let hay = text.as_bytes();
    let needle = needle.as_bytes();
    let mut found = Vec::new();
    let Some(&first) = needle.first() else { return found };
    let (lower, upper) = (first.to_ascii_lowercase(), first.to_ascii_uppercase());
    let mut i = 0;
    while i + needle.len() <= hay.len() && found.len() < limit {
        let Some(n) = hay[i..=hay.len() - needle.len()].iter().position(|&c| c == lower || c == upper) else {
            break;
        };
        i += n;
        if hay[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            found.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indents_json_as_serde_does() {
        let text = r#" {"a":[1, 2,{"b":"x,]\"{"}],"e":{},"f":[ ],"g":"é"} "#;
        let value: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(pretty_json(text).unwrap(), serde_json::to_string_pretty(&value).unwrap());
        assert_eq!(pretty_json("[]").unwrap(), "[]");
        assert!(pretty_json("[1, 2").is_none());
        assert!(pretty_json("[1}").is_none());
        assert!(pretty_json("[1] x").is_none());
        assert!(pretty_json("\"just a string\"").is_none());
        assert!(pretty_json("{\"open").is_none());
    }

    #[test]
    fn rows_wrap_long_lines() {
        let text = "ab\nabcdefghijé\n\nx";
        let rows = Rows::new(text, 8);
        let shown: Vec<_> = (0..rows.len()).map(|i| (rows.row(text, i), rows.line(i))).collect();
        assert_eq!(shown, [("ab", Some(0)), ("abcdefgh", Some(1)), ("ijé", None), ("", Some(2)), ("x", Some(3))]);
        assert_eq!(rows.line_count(), 4);
        assert_eq!(rows.row_of(text.find('j').unwrap()), 2);
        assert_eq!(rows.row_of(text.len() - 1), 4);
    }

    #[test]
    fn finds_without_case() {
        let text = "Name: x, name: y, NAMES";
        assert_eq!(find(text, "name", 10), [0, 9, 18]);
        assert_eq!(find(text, "name", 2), [0, 9]);
        assert_eq!(find(text, "", 10), Vec::<usize>::new());
        assert_eq!(find("aaa", "aa", 10), [0]);
        assert_eq!(find("é é", "é", 10), [0, 3]);
    }
}
