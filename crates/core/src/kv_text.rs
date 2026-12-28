//! Key/value rows as a `Key: Value` text block, for bulk editing params and
//! headers: one line per row, a leading `#` marks a disabled row, and N rows
//! make N lines (blank ones included) so nothing silently disappears.

/// A row as text knows it: no id, no secret flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRow {
    pub key: String,
    pub value: String,
    pub enabled: bool,
}

impl TextRow {
    pub fn new(key: &str, value: &str, enabled: bool) -> Self {
        Self { key: key.into(), value: value.into(), enabled }
    }
}

pub fn serialize<'a>(rows: impl IntoIterator<Item = &'a TextRow>) -> String {
    rows.into_iter().map(line).collect::<Vec<_>>().join("\n")
}

fn line(row: &TextRow) -> String {
    // An enabled key starting with "#" would read back as disabled: one more
    // "#" escapes it. A disabled line's marker is "# ", so it never starts "##".
    let key = if row.enabled && row.key.starts_with('#') { format!("#{}", row.key) } else { row.key.clone() };
    let prefix = if row.enabled { "" } else { "# " };
    if row.value.is_empty() { format!("{prefix}{key}:") } else { format!("{prefix}{key}: {}", row.value) }
}

/// The rows `text` describes. Empty text is no rows at all, so clearing
/// the block clears the list; any other blank line is a blank row.
pub fn parse(text: &str) -> Vec<TextRow> {
    if text.is_empty() {
        return Vec::new();
    }
    text.replace("\r\n", "\n").replace('\r', "\n").split('\n').map(parse_line).collect()
}

fn parse_line(line: &str) -> TextRow {
    if let Some(rest) = line.strip_prefix("##") {
        // The escape `line` writes for an enabled key starting with "#".
        let (key, value) = key_value(&format!("#{rest}"));
        return TextRow { key, value, enabled: true };
    }
    if let Some(rest) = line.strip_prefix('#') {
        let (key, value) = key_value(rest.strip_prefix(' ').unwrap_or(rest));
        return TextRow { key, value, enabled: false };
    }
    let (key, value) = key_value(line);
    TextRow { key, value, enabled: true }
}

/// Splits at the first colon that is followed by a space or ends the line:
/// keys like `filter:eq` keep their own colon.
fn key_value(body: &str) -> (String, String) {
    let bytes = body.as_bytes();
    let split = (0..bytes.len()).find(|&i| bytes[i] == b':' && (i + 1 == bytes.len() || bytes[i + 1] == b' '));
    match split {
        None => (body.to_owned(), String::new()),
        Some(i) => {
            let rest = &body[i + 1..];
            (body[..i].to_owned(), rest.strip_prefix(' ').unwrap_or(rest).to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trips(rows: &[TextRow], text: &str) {
        assert_eq!(serialize(rows), text);
        assert_eq!(parse(text), rows);
    }

    #[test]
    fn writes_and_reads_rows() {
        round_trips(
            &[TextRow::new("Accept", "application/json", true), TextRow::new("X-Trace", "abc", true)],
            "Accept: application/json\nX-Trace: abc",
        );
        round_trips(&[TextRow::new("X-Debug", "1", false)], "# X-Debug: 1");
        round_trips(&[TextRow::new("X-Empty", "", true)], "X-Empty:");
        round_trips(&[TextRow::new("Authorization", "Bearer abc:123", true)], "Authorization: Bearer abc:123");
    }

    #[test]
    fn keys_starting_with_a_hash_or_holding_a_colon_survive() {
        round_trips(&[TextRow::new("#token", "abc", true)], "##token: abc");
        round_trips(&[TextRow::new("#token", "abc", false)], "# #token: abc");
        round_trips(&[TextRow::new("filter:eq", "5", true)], "filter:eq: 5");
        round_trips(&[TextRow::new("filter:eq", "", true)], "filter:eq:");
    }

    #[test]
    fn reads_loose_text() {
        assert_eq!(
            parse("# X-Debug: 1\n#X-Trace: 2"),
            [TextRow::new("X-Debug", "1", false), TextRow::new("X-Trace", "2", false)]
        );
        assert_eq!(parse("Accept"), [TextRow::new("Accept", "", true)]);
        assert_eq!(
            parse("a: 1\r\nb: 2\r"),
            [TextRow::new("a", "1", true), TextRow::new("b", "2", true), TextRow::new("", "", true)]
        );
        assert_eq!(parse(""), []);
        assert_eq!(parse("a: 1\n").len(), 2);
    }
}
