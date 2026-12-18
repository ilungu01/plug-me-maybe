//! The frontend ↔ backend contract: commands the windows may invoke and the events
//! they receive. `ui/shared.js` mirrors this file; keep the two in sync (and the
//! command list in `build.rs`).

use tauri::{AppHandle, Emitter, Manager, State as TauriState};

use crate::service::{AppState, Snapshot};
use crate::settings::{self, Settings};
use crate::windows_ui::MAIN_LABEL;

/// Sent to the main window with a [`Snapshot`] whenever what it shows changed.
pub const DEVICES_UPDATED: &str = "devices-updated";

/// Everything the main window shows.
#[tauri::command]
pub fn get_state(state: TauriState<'_, AppState>) -> Snapshot {
    state.lock().snapshot()
}

/// Validates (clamps) and saves the settings, then re-checks the devices so new
/// thresholds and intervals apply at once. Returns the settings as saved.
#[tauri::command]
pub fn set_settings(
    state: TauriState<'_, AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    // `Settings`' Deserialize already validated and clamped the values.
    let path = {
        let mut st = state.lock();
        st.settings = settings.clone();
        st.settings_path.clone()
    };
    state.request_refresh();
    if let Some(path) = path {
        settings::save(&path, &settings).map_err(|e| format!("Couldn't save the settings: {e}"))?;
    }
    Ok(settings)
}

/// Read the devices now instead of waiting for the next poll.
#[tauri::command]
pub fn refresh_now(state: TauriState<'_, AppState>) {
    state.request_refresh();
}

/// Pushes a fresh [`Snapshot`] to the main window, if it is open. With no window
/// there is nothing to do, so no webview is ever woken up for nothing.
pub fn emit_devices_updated(app: &AppHandle) {
    if app.get_webview_window(MAIN_LABEL).is_none() {
        return;
    }
    let snapshot = app.state::<AppState>().lock().snapshot();
    if let Err(e) = app.emit_to(MAIN_LABEL, DEVICES_UPDATED, snapshot) {
        eprintln!("window: cannot send {DEVICES_UPDATED}: {e}");
    }
}
