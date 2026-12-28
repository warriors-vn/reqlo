//! JSON typed into an editor: whether it parses, and tidied up.

/// Why `text` isn't JSON, or None when it is or is blank.
pub fn problem(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(text).err().map(|e| e.to_string())
}

/// `text` indented two spaces with its keys in their order, or None when
/// it isn't JSON (a `{{variable}}` standing in for a value, say).
pub fn format(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    serde_json::to_string_pretty(&value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_why_text_is_not_json() {
        assert_eq!(problem(""), None);
        assert_eq!(problem("  \n"), None);
        assert_eq!(problem(r#"{"a": 1}"#), None);
        let why = problem("{\"a\": }").unwrap();
        assert!(why.contains("line 1 column 7"), "{why}");
    }

    #[test]
    fn formats_keeping_key_order() {
        assert_eq!(
            format(r#"{"b":1,"a":[true,null]}"#).unwrap(),
            "{\n  \"b\": 1,\n  \"a\": [\n    true,\n    null\n  ]\n}"
        );
        assert_eq!(format(r#"{"id": {{userId}}}"#), None);
    }
}
