//! The frontend ↔ backend contract: commands the windows may invoke and the events
//! they receive. `ui/shared.js` mirrors this file; keep the two in sync (and the
//! command list in `build.rs`).

use tauri::{AppHandle, Emitter, Manager, State as TauriState, WebviewWindow};

use crate::island::IslandInfo;
use crate::model::AlertCard;
use crate::service::{AppState, DeviceDetails, Moment, Snapshot};
use crate::settings::{self, Settings};
use crate::windows_ui::MAIN_LABEL;

/// Sent to the island with a [`Snapshot`] whenever what it shows changed.
pub const DEVICES_UPDATED: &str = "devices-updated";
/// Sent to the island when it should close (PLAN §5.1): the page saves a pending
/// settings edit, plays its close animation and closes its window.
pub const ISLAND_CLOSE: &str = "island-close";
/// Sent to the island when it should shrink into its pill, with the collapse's turn:
/// the page saves a pending settings edit, shrinks, then calls `island_shrunk` with
/// that turn.
pub const ISLAND_COLLAPSE: &str = "island-collapse";
/// Sent to the island's pill when it should grow again, with the [`IslandInfo`] of
/// the screen it is on now.
pub const ISLAND_EXPAND: &str = "island-expand";
/// Sent to one alert card with its [`AlertCard`] when its level or estimate changed.
pub const ALERT_UPDATED: &str = "alert-updated";
/// Sent to the island with the [`Moment`]s of a reading: the pill says each for a
/// few seconds, one after the other. An open island ignores them.
pub const PILL_MOMENT: &str = "pill-moment";

/// *Remind me in 30 min* on an alert card, in monitor seconds.
pub const SNOOZE_SECS: f64 = 30.0 * 60.0;

/// Everything the island shows.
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
    // `Settings`' Deserialize already validated and clamped the values. The device
    // pages own the muted list: the form never changes it.
    let mut settings = settings;
    let path = {
        let mut st = state.lock();
        settings.muted_devices = st.settings.muted_devices.clone();
        st.settings = settings.clone();
        st.settings_path.clone()
    };
    state.request_refresh();
    if let Some(path) = path {
        settings::save(&path, &settings).map_err(|e| format!("Couldn't save the settings: {e}"))?;
    }
    Ok(settings)
}

/// What a device page shows besides the device's row: its battery over the last day,
/// a snoozed reminder, and how long ago the devices were read.
#[tauri::command]
pub fn device_details(state: TauriState<'_, AppState>, id: String) -> DeviceDetails {
    state.lock().device_details(&id)
}

/// Turns a device's warnings off (`muted`) or back on, saves the settings, and re-checks
/// the devices so the list, the tray and an open card follow at once. Returns the
/// settings as saved.
#[tauri::command]
pub fn set_device_muted(
    state: TauriState<'_, AppState>,
    id: String,
    muted: bool,
) -> Result<Settings, String> {
    let (settings, path) = {
        let mut st = state.lock();
        st.settings.set_muted(&id, muted);
        (st.settings.clone(), st.settings_path.clone())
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

/// The island page wants its window `height` logical px tall, padding included.
/// Rust clamps it to the screen and keeps the island hanging from the top centre;
/// in window mode nothing happens.
#[tauri::command]
pub fn island_resize(app: AppHandle, window: WebviewWindow, height: f64) {
    if window.label() == MAIN_LABEL {
        crate::windows_ui::resize_island(&app, height);
    }
}

/// The pill was clicked (or Enter or Space pressed on it): open it again.
#[tauri::command]
pub fn island_expand(app: AppHandle, window: WebviewWindow) {
    if window.label() == MAIN_LABEL {
        crate::windows_ui::expand_island(&app);
    }
}

/// Esc, or a click on the transparent padding: shrink into the pill. Window mode
/// closes instead (the page calls `close()` there).
#[tauri::command]
pub fn island_collapse(app: AppHandle, window: WebviewWindow) {
    if window.label() == MAIN_LABEL {
        crate::windows_ui::collapse_island(&app);
    }
}

/// The page has shrunk into the pill of collapse `turn`: Rust makes the window the
/// pill's size and lets clicks beside it through.
#[tauri::command]
pub fn island_shrunk(app: AppHandle, window: WebviewWindow, turn: u64) {
    if window.label() == MAIN_LABEL {
        crate::windows_ui::island_shrunk(&app, turn);
    }
}

/// The page draws the pill `width` logical px wide now. While the window is the
/// pill's size, only that much of it takes clicks (Windows and X11; macOS lets clicks
/// through transparent pixels by itself).
#[tauri::command]
pub fn island_pill_width(app: AppHandle, window: WebviewWindow, width: f64) {
    if window.label() == MAIN_LABEL {
        crate::windows_ui::set_pill_width(&app, width);
    }
}

/// Tells the island's pill what to say (see [`PILL_MOMENT`]), if there is an island.
pub fn emit_pill_moments(app: &AppHandle, moments: &[Moment]) {
    if app.get_webview_window(MAIN_LABEL).is_none() {
        return;
    }
    if let Err(e) = app.emit_to(MAIN_LABEL, PILL_MOMENT, moments) {
        eprintln!("window: cannot send {PILL_MOMENT}: {e}");
    }
}

/// Pushes a fresh [`Snapshot`] to the island, if it is open. With no island there is
/// nothing to do, so no webview is ever woken up for nothing.
pub fn emit_devices_updated(app: &AppHandle) {
    if app.get_webview_window(MAIN_LABEL).is_none() {
        return;
    }
    let snapshot = app.state::<AppState>().lock().snapshot();
    if let Err(e) = app.emit_to(MAIN_LABEL, DEVICES_UPDATED, snapshot) {
        eprintln!("window: cannot send {DEVICES_UPDATED}: {e}");
    }
}

/// Asks the island's page to close (see [`ISLAND_CLOSE`]).
pub fn emit_island_close(app: &AppHandle) {
    if let Err(e) = app.emit_to(MAIN_LABEL, ISLAND_CLOSE, ()) {
        eprintln!("window: cannot send {ISLAND_CLOSE}: {e}");
    }
}

/// Asks the island's page to shrink into its pill (see [`ISLAND_COLLAPSE`]).
pub fn emit_island_collapse(app: &AppHandle, turn: u64) {
    if let Err(e) = app.emit_to(MAIN_LABEL, ISLAND_COLLAPSE, turn) {
        eprintln!("window: cannot send {ISLAND_COLLAPSE}: {e}");
    }
}

/// Asks the island's pill to grow again (see [`ISLAND_EXPAND`]).
pub fn emit_island_expand(app: &AppHandle, info: &IslandInfo) {
    if let Err(e) = app.emit_to(MAIN_LABEL, ISLAND_EXPAND, info) {
        eprintln!("window: cannot send {ISLAND_EXPAND}: {e}");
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `ui/shared.js` listens for these events and invokes these commands by name.
    #[test]
    fn the_page_uses_the_same_event_and_command_names() {
        let page = include_str!("../../ui/shared.js");
        let events = [
            DEVICES_UPDATED,
            ISLAND_CLOSE,
            ISLAND_COLLAPSE,
            ISLAND_EXPAND,
            ALERT_UPDATED,
            PILL_MOMENT,
        ];
        for event in events {
            assert!(page.contains(&format!("'{event}'")), "event {event}");
        }
        // The commands the app allows, as `build.rs` lists them.
        let build = include_str!("../build.rs");
        let list = build
            .split_once("const COMMANDS: &[&str] = &[")
            .and_then(|(_, rest)| rest.split_once("];"))
            .map(|(list, _)| list)
            .expect("build.rs lists the commands");
        let commands: Vec<&str> = list
            .lines()
            .filter_map(|line| line.trim().strip_prefix('"')?.split_once('"'))
            .map(|(name, _)| name)
            .collect();
        assert!(commands.contains(&"island_shrunk"), "{commands:?}");
        for command in commands {
            assert!(page.contains(&format!("'{command}'")), "command {command}");
        }
    }
}
