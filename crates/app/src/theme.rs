//! Colors and formatting shared across views.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Hsla};
use reqlo_core::model::{ApiRequest, HttpMethod, Protocol};

/// One hue per method, shared by every method badge.
pub fn method_color(method: HttpMethod, cx: &App) -> Hsla {
    let t = cx.theme();
    match method {
        HttpMethod::Get => t.green,
        HttpMethod::Post => t.yellow,
        HttpMethod::Put => t.blue,
        HttpMethod::Patch => t.magenta,
        HttpMethod::Delete => t.red,
        HttpMethod::Head | HttpMethod::Options => t.cyan,
    }
}

/// The badge a request shows in lists: its method, or WS for a WebSocket.
pub fn request_badge(request: &ApiRequest, cx: &App) -> (&'static str, Hsla) {
    match request.protocol {
        Protocol::Websocket if request.websocket.mqtt.enabled => ("MQTT", cx.theme().cyan),
        Protocol::Websocket if request.websocket.socket_io.enabled => ("SIO", cx.theme().cyan),
        Protocol::Websocket => ("WS", cx.theme().cyan),
        Protocol::Grpc => ("gRPC", cx.theme().blue_light),
        Protocol::Http => (request.method.as_str(), method_color(request.method, cx)),
    }
}

pub fn status_color(status: u16, cx: &App) -> Hsla {
    let t = cx.theme();
    match status {
        200..=299 => t.green,
        101 | 300..=399 => t.blue,
        400..=499 => t.yellow,
        _ => t.red,
    }
}

pub fn format_bytes(n: usize) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

pub fn format_duration(d: std::time::Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 1000.0 { format!("{ms:.0} ms") } else { format!("{:.2} s", ms / 1000.0) }
}

/// A file drop target under the pointer: a primary tint with a primary
/// edge, plain enough to see at a glance but lighter than a selection.
pub fn drop_colors(cx: &App) -> (Hsla, Hsla) {
    let primary = cx.theme().primary;
    (primary.opacity(0.12), primary.opacity(0.7))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_and_times() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1_048_576), "3.0 MB");
        assert_eq!(format_duration(std::time::Duration::from_millis(42)), "42 ms");
        assert_eq!(format_duration(std::time::Duration::from_millis(1500)), "1.50 s");
    }
}
