//! Windows are created on demand and destroyed when closed, never hidden, so no
//! webview stays alive in the background (PLAN §2).

use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const MAIN_LABEL: &str = "main";

/// Opens the main window, or brings it to the front if it is already open.
pub fn open_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }

    let result = WebviewWindowBuilder::new(app, MAIN_LABEL, WebviewUrl::App("index.html".into()))
        .title(crate::APP_NAME)
        .inner_size(420.0, 560.0)
        .min_inner_size(340.0, 400.0)
        .resizable(true)
        .center()
        // Shown once the page has loaded, so it doesn't flash an unstyled frame.
        .visible(false)
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished {
                let _ = window.show();
                let _ = window.set_focus();
            }
        })
        .build();
    if let Err(e) = result {
        eprintln!("window: cannot open the main window: {e}");
    }
}
