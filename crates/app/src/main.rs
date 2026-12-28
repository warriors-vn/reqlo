#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assertion_editor;
mod assets;
mod auth_editor;
mod code_view;
mod curl_import;
mod files;
mod form_editor;
mod gql_complete;
mod history_view;
mod kv_editor;
mod net;
mod request_editor;
mod response_view;
mod runner_view;
mod theme;
mod var_suggest;
mod workbench;
mod ws_console;

use gpui_kit::*;
use reqlo_store::Store;

fn main() {
    let path = Store::default_path();
    let store = match Store::open(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("reqlo: can't open {}: {e}", path.display());
            std::process::exit(1);
        }
    };

    gpui_kit::application().with_assets(assets::AppAssets).run(move |cx| {
        gpui_kit::init(cx);
        workbench::keys::init(cx);
        #[cfg(feature = "driver")]
        files::drop_keys::init(cx);
        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Reqlo".into()), ..Default::default() }),
            window_min_size: Some(size(px(800.), px(500.))),
            app_id: Some("reqlo".into()),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| workbench::Workbench::new(store, window, cx)))
            .detach_and_log_err(cx);
    });
}
