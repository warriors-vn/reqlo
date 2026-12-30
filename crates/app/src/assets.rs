//! Reqlo's icons: Phosphor (regular weight, MIT, see
//! assets/icons/LICENSE-phosphor), served at the component library's own
//! icon paths so its built-in icons are Phosphor too. Anything not listed
//! here falls back to the library's bundle.

use std::borrow::Cow;

use gpui_kit::assets::Assets;
use gpui_kit::component::IconNamed;
use gpui_kit::{AssetSource, Result, SharedString};

macro_rules! icons {
    ($($name:literal,)*) => {
        const ICONS: &[(&str, &[u8])] =
            &[$((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*];
    };
}

icons! {
    "arrow-u-down-left",
    "broom",
    "git-diff",
    "chart-line",
    "tree-structure",
    "sparkle",
    "shield-slash",
    "shield-check",
    "a-large-small",
    "arrow-down",
    "arrow-left",
    "arrow-right",
    "arrow-up",
    "asterisk",
    "ban",
    "battery-charging",
    "battery-full",
    "battery-low",
    "battery-medium",
    "battery",
    "battery-warning",
    "bell",
    "book-open",
    "bot",
    "braces",
    "building-2",
    "calendar",
    "case-sensitive",
    "chart-pie",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevrons-up-down",
    "chevron-up",
    "circle-alert",
    "circle",
    "circle-check",
    "circle-user",
    "circle-x",
    "close",
    "copy",
    "cpu",
    "dash",
    "delete",
    "download",
    "ellipsis",
    "ellipsis-vertical",
    "external-link",
    "eye-off",
    "eye",
    "file",
    "file-text",
    "folder-closed",
    "folder-open",
    "folder",
    "frame",
    "gallery-vertical-end",
    "github",
    "globe",
    "hard-drive",
    "heart-off",
    "heart",
    "inbox",
    "info",
    "inspector",
    "layout-dashboard",
    "loader-circle",
    "loader",
    "map",
    "maximize",
    "memory-stick",
    "menu",
    "mic",
    "minimize",
    "minus",
    "moon",
    "network",
    "palette",
    "panel-bottom-open",
    "panel-bottom",
    "panel-left-close",
    "panel-left-open",
    "panel-left",
    "panel-right-close",
    "panel-right-open",
    "panel-right",
    "pause",
    "pencil",
    "play",
    "plus",
    "redo-2",
    "redo",
    "refresh-cw",
    "replace",
    "resize-corner",
    "rotate-cw",
    "route",
    "rows",
    "search",
    "settings-2",
    "settings",
    "sort-ascending",
    "sort-descending",
    "square",
    "square-terminal",
    "star-fill",
    "star-off",
    "star",
    "sun",
    "text-align-left",
    "thumbs-down",
    "thumbs-up",
    "timer",
    "triangle-alert",
    "undo-2",
    "undo",
    "user",
    "whole-word",
    "window-close",
    "window-maximize",
    "window-minimize",
    "window-restore",
}

/// Icons Reqlo draws that the component library has no name for.
#[derive(Clone, Copy)]
pub enum Ph {
    Timer,
    Route,
    Download,
    Circle,
    Pencil,
    Star,
    StarFill,
    Braces,
    Rows,
    TextAlignLeft,
    Sparkle,
    Broom,
    TreeStructure,
    Wrap,
    ShieldSlash,
    ShieldCheck,
    GitDiff,
    ChartLine,
}

impl IconNamed for Ph {
    fn path(self) -> SharedString {
        match self {
            Ph::Timer => "icons/timer.svg",
            Ph::Route => "icons/route.svg",
            Ph::Download => "icons/download.svg",
            Ph::Circle => "icons/circle.svg",
            Ph::Pencil => "icons/pencil.svg",
            Ph::Star => "icons/star.svg",
            Ph::StarFill => "icons/star-fill.svg",
            Ph::Braces => "icons/braces.svg",
            Ph::Rows => "icons/rows.svg",
            Ph::TextAlignLeft => "icons/text-align-left.svg",
            Ph::Sparkle => "icons/sparkle.svg",
            Ph::Broom => "icons/broom.svg",
            Ph::TreeStructure => "icons/tree-structure.svg",
            Ph::Wrap => "icons/arrow-u-down-left.svg",
            Ph::ShieldSlash => "icons/shield-slash.svg",
            Ph::ShieldCheck => "icons/shield-check.svg",
            Ph::GitDiff => "icons/git-diff.svg",
            Ph::ChartLine => "icons/chart-line.svg",
        }
        .into()
    }
}

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ICONS.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| SharedString::from(*p)));
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every icon the component library draws has a Phosphor stand-in.
    #[test]
    fn covers_the_component_icons() {
        let paths = Assets.list("icons/").unwrap();
        assert!(paths.len() > 90, "the library lists {} icons", paths.len());
        for path in paths {
            assert!(ICONS.iter().any(|(p, _)| *p == path.as_ref()), "no Phosphor icon for {path}");
        }
    }
}
