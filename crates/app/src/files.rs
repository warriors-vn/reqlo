//! Asking the user for files.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use gpui_kit::*;

pub type Picked = Pin<Box<dyn Future<Output = Option<Vec<PathBuf>>>>>;

/// Opens the system's file picker. While a driver runs the app (headless
/// debugging), the picker would open on the real desktop through the
/// portal, so `REQLO_PICK_FILES` (paths separated by `:`) answers instead,
/// and without it nothing is picked.
pub fn pick(multiple: bool, cx: &App) -> Picked {
    if std::env::var_os("GPUI_KIT_DRIVER").is_some() {
        let paths = Some(env_paths("REQLO_PICK_FILES")).filter(|paths| !paths.is_empty());
        return Box::pin(async move { paths });
    }
    let answer = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple,
        prompt: Some("Choose".into()),
    });
    Box::pin(async move { answer.await.ok()?.ok()? })
}

/// Asks for a folder, the same way `pick` asks for files.
pub fn pick_folder(cx: &App) -> Picked {
    if std::env::var_os("GPUI_KIT_DRIVER").is_some() {
        let paths = Some(env_paths("REQLO_PICK_FILES")).filter(|paths| !paths.is_empty());
        return Box::pin(async move { paths });
    }
    let answer = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    Box::pin(async move { answer.await.ok()?.ok()? })
}

pub type Saved = Pin<Box<dyn Future<Output = Option<PathBuf>>>>;

/// Asks where to save a new file, suggesting `name` in `dir`. Under a
/// driver, `REQLO_SAVE_PATH` answers instead, for the same reason as `pick`.
pub fn save_path(dir: &std::path::Path, name: &str, cx: &App) -> Saved {
    if std::env::var_os("GPUI_KIT_DRIVER").is_some() {
        let path = std::env::var_os("REQLO_SAVE_PATH").map(PathBuf::from);
        return Box::pin(async move { path });
    }
    let answer = cx.prompt_for_new_path(dir, Some(name));
    Box::pin(async move { answer.await.ok()?.ok()? })
}

/// Paths listed in an environment variable, separated by `:`.
fn env_paths(var: &str) -> Vec<PathBuf> {
    std::env::var(var)
        .map(|list| list.split(':').filter(|p| !p.is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// A driver can't drag files in from the desktop, so in driver builds two
/// keys stand in for it, at the pointer (put it there with `move`):
/// ctrl-alt-shift-h drags in the `REQLO_DROP_FILES` paths, ctrl-alt-shift-d
/// drops them. They go through the same events a real drop does.
#[cfg(feature = "driver")]
pub mod drop_keys {
    use super::*;

    actions!(reqlo_driver, [DragFilesIn, DropFiles]);

    pub fn init(cx: &mut App) {
        cx.bind_keys([
            KeyBinding::new("ctrl-alt-shift-h", DragFilesIn, None),
            KeyBinding::new("ctrl-alt-shift-d", DropFiles, None),
        ]);
        cx.on_action(|_: &DragFilesIn, cx| {
            dispatch(cx, |position| {
                let paths = ExternalPaths(env_paths("REQLO_DROP_FILES").into_iter().collect());
                vec![FileDropEvent::Entered { position, paths }, FileDropEvent::Pending { position }]
            })
        });
        cx.on_action(|_: &DropFiles, cx| dispatch(cx, |position| vec![FileDropEvent::Submit { position }]));
    }

    fn dispatch(cx: &mut App, events: impl FnOnce(Point<Pixels>) -> Vec<FileDropEvent> + 'static) {
        let Some(handle) = cx.active_window().or_else(|| cx.windows().first().copied()) else { return };
        // The key arrives while its window is being updated; send the drop
        // once that's over, as the platform would.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                for event in events(window.mouse_position()) {
                    window.dispatch_event(PlatformInput::FileDrop(event), cx);
                }
                window.refresh();
            });
        });
    }
}
