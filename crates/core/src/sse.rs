//! Server-Sent Events framing, for showing a `text/event-stream` body as
//! its events. Display only: no reconnects and no `retry:`.

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
}

pub fn is_event_stream(content_type: &str) -> bool {
    content_type.to_ascii_lowercase().contains("text/event-stream")
}

/// The events in `text`. Frames end at a blank line, `data:` lines join with
/// a newline, and a line starting with `:` is a comment. An unfinished last
/// frame still counts, since this also reads a stream that is arriving.
pub fn parse_events(text: &str) -> Vec<SseEvent> {
    let mut events = Vec::new();
    let mut current = SseEvent::default();
    let mut data: Vec<&str> = Vec::new();
    let mut flush = |current: &mut SseEvent, data: &mut Vec<&str>| {
        if data.is_empty() && current.event.is_none() && current.id.is_none() {
            return;
        }
        let mut event = std::mem::take(current);
        event.data = data.join("\n");
        data.clear();
        events.push(event);
    };
    for line in text.split("\r\n").flat_map(|l| l.split(['\r', '\n'])) {
        if line.is_empty() {
            flush(&mut current, &mut data);
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "data" => data.push(value),
            "event" => current.event = Some(value.to_owned()),
            "id" => current.id = Some(value.to_owned()),
            _ => {}
        }
    }
    flush(&mut current, &mut data);
    events
}

/// An event's data, pretty-printed when it is JSON.
pub fn display_data(data: &str) -> String {
    serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .filter(|v| v.is_object() || v.is_array())
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| data.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frames() {
        let text =
            ": hello\r\nevent: tick\r\nid: 1\r\ndata: {\"n\":1}\r\n\r\ndata: a\ndata:b\n\nretry: 10\ndata: partial";
        let events = parse_events(text);
        assert_eq!(events.len(), 3);
        assert_eq!(events[0], SseEvent { event: Some("tick".into()), data: "{\"n\":1}".into(), id: Some("1".into()) });
        assert_eq!(events[1].data, "a\nb");
        assert_eq!(events[2], SseEvent { event: None, data: "partial".into(), id: None });
        assert!(parse_events("\n\n: only a comment\n").is_empty());
        assert_eq!(display_data("{\"n\":1}"), "{\n  \"n\": 1\n}");
        assert_eq!(display_data("42"), "42");
        assert!(is_event_stream("text/event-stream; charset=utf-8"));
    }
}
