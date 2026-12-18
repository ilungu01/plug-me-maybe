//! The frontend ↔ backend contract: commands the windows may invoke and the events
//! they receive. `ui/shared.js` mirrors this file; keep the two in sync (and the
//! command list in `build.rs`).

use tauri::{AppHandle, Emitter, Manager, State as TauriState, WebviewWindow};

use crate::model::AlertCard;
use crate::service::{AppState, Snapshot};
use crate::settings::{self, Settings};
use crate::windows_ui::MAIN_LABEL;

/// Sent to the main window with a [`Snapshot`] whenever what it shows changed.
pub const DEVICES_UPDATED: &str = "devices-updated";
/// Sent to one alert card with its [`AlertCard`] when its level or estimate changed.
pub const ALERT_UPDATED: &str = "alert-updated";

/// *Remind me in 30 min* on an alert card, in monitor seconds.
pub const SNOOZE_SECS: f64 = 30.0 * 60.0;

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
    state.request_user_refresh();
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

// ---- alert cards ----
//
// These act on the calling window's own alert only (found by its label), so a card
// can't read, snooze or dismiss another device's alert.

/// The card's content, or `None` if its alert is already gone.
#[tauri::command]
pub fn get_alert(window: WebviewWindow, state: TauriState<'_, AppState>) -> Option<AlertCard> {
    state
        .lock()
        .card(window.label())
        .map(|card| AlertCard::from(&card.alert))
}

/// *Remind me in 30 min*: silence this device for 30 minutes and close the card.
/// Async so the window is closed from outside its own IPC callback.
#[tauri::command]
pub async fn snooze(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    {
        let state = app.state::<AppState>();
        let mut st = state.lock();
        if let Some(device_id) = st.card(window.label()).map(|c| c.alert.device_id.clone()) {
            st.monitor.snooze(&device_id, SNOOZE_SECS);
        }
    }
    window.close().map_err(|e| e.to_string())
}

/// *Dismiss*: close the card. The alert stays counted, so it won't repeat until
/// the device recovers and drains again.
#[tauri::command]
pub async fn dismiss_alert(window: WebviewWindow) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

/// Pushes fresh content to one open card.
pub fn emit_alert_updated(app: &AppHandle, label: &str, card: &AlertCard) {
    if let Err(e) = app.emit_to(label, ALERT_UPDATED, card) {
        eprintln!("window: cannot send {ALERT_UPDATED}: {e}");
    }
}
