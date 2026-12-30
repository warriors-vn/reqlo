#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assertion_editor;
mod assets;
mod auth_editor;
mod big_view;
mod cli;
mod code_view;
mod curl_import;
mod docs_view;
mod files;
mod form_editor;
mod git_history;
mod git_panel;
mod gql_complete;
mod history_view;
mod i18n;
mod kv_editor;
mod mock_server;
mod net;
mod record_proxy;
mod request_editor;
mod response_view;
mod runner_view;
mod self_update;
mod theme;
mod var_suggest;
mod workbench;
mod ws_console;

use gpui_kit::component::{TitleBar, WindowExt as _, notification::Notification};
use gpui_kit::*;
use reqlo_store::Store;
use rust_i18n::t;

rust_i18n::i18n!("locales", fallback = "en");

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => std::process::exit(cli::main(&args[1..], false)),
        Some("send") => std::process::exit(cli::main(&args[1..], true)),
        Some("mock") => std::process::exit(cli::mock(&args[1..])),
        Some("--version" | "-V") => {
            println!("reqlo {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => {}
    }
    let path = Store::default_path();
    let store = match Store::open_sealed(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("reqlo: can't open {}: {e}", path.display());
            std::process::exit(1);
        }
    };

    i18n::init(&store);

    // Each copy of the app keeps the workspace in memory and saves over the
    // other's changes, so a second one warns. The lock goes with the process.
    let lock = std::fs::File::options().create(true).truncate(false).write(true).open(path.with_extension("lock"));
    let alone = match &lock {
        Ok(file) => {
            // Started by an update: the copy it replaced may still be closing.
            let tries = if std::env::var_os(self_update::UPDATED_ENV).is_some() { 100 } else { 1 };
            (0..tries).any(|i| {
                if i > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                file.try_lock().is_ok()
            })
        }
        Err(_) => true,
    };
    self_update::clean_up();

    gpui_kit::application().with_assets(assets::AppAssets).run(move |cx| {
        gpui_kit::init(cx);
        // Bottom right: at the top they cover Code and Send.
        cx.global_mut::<gpui_kit::component::Theme>().notification.placement = Anchor::BottomRight;
        workbench::keys::init(cx);
        // The title bar's close button only removes the window.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        #[cfg(feature = "driver")]
        files::drop_keys::init(cx);
        let _lock = &lock;
        open_window(store, false, !alone, cx);
    });
}

/// Opens a window on `store`. A `secondary` one, opened from another, starts
/// without tabs and leaves the background work (schedules, folder sync, the
/// update check) to the first. `other_process` warns that another Reqlo
/// already has the data open.
pub(crate) fn open_window(store: Store, secondary: bool, other_process: bool, cx: &mut App) {
    // Each further window a step down and right of the one before.
    let step = px(32.) * cx.windows().len() as f32;
    let mut bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
    bounds.origin += point(step, step);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // The window draws its own title bar, with minimize, maximize and
        // close: GNOME on Wayland draws none for it.
        titlebar: Some(TitlebarOptions { title: Some("Reqlo".into()), ..TitleBar::title_bar_options() }),
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: Some(size(px(800.), px(500.))),
        app_id: Some("reqlo".into()),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
        if other_process {
            window.defer(cx, |window, cx| {
                let note = Notification::warning(t!("window.second").into_owned())
                    .title(t!("window.already_open").into_owned())
                    .autohide(false);
                window.push_notification(note, cx);
            });
        }
        if !secondary && std::env::var_os(self_update::UPDATED_ENV).is_some() {
            window.defer(cx, |window, cx| {
                let message = t!("update.done", version = env!("CARGO_PKG_VERSION")).into_owned();
                window.push_notification(Notification::success(message), cx);
            });
        }
        cx.new(|cx| workbench::Workbench::new(store, secondary, window, cx))
    })
    .detach_and_log_err(cx);
}
