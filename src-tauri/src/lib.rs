//! Plug Me Maybe: a tray app that warns before Bluetooth devices run out of battery.
//!
//! The app starts with no windows at all; the tray icon is its only permanent UI.
//! Windows are created on demand and destroyed on close (PLAN §2), so the process
//! must keep running with zero windows. See [`on_run_event`].

pub mod model;
pub mod monitor;
pub mod settings;
mod tray;

use tauri::{App, AppHandle, RunEvent};

/// Display name used in window titles, the tray tooltip and notifications.
pub const APP_NAME: &str = "Plug Me Maybe";

pub fn run() {
    let app = tauri::Builder::default()
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("error while building the Tauri application");

    app.run(on_run_event);
}

fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    // Run as an accessory app on macOS: no Dock icon, no app menu.
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);

    tray::create(app.handle())?;
    Ok(())
}

fn on_run_event(_app: &AppHandle, event: RunEvent) {
    // `code == None` means the last window was closed (a user-initiated close):
    // keep running in the tray. An explicit `app.exit(n)` (tray → Quit) has `Some(n)`.
    if let RunEvent::ExitRequested {
        code: None, api, ..
    } = event
    {
        api.prevent_exit();
    }
}
