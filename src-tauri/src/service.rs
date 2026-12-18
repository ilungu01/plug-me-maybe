//! The core loop: backend → monitor → tray, main window, notifications and alert
//! cards.
//!
//! One async task waits on whichever comes first: the poll timer, a *Refresh now*
//! request, or a change event from the backend. Each wake-up reads the devices on a
//! blocking thread, feeds the monitor, and updates the tray only if what it shows
//! changed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;

use crate::backends::{Backend, ReadRequest};
use tauri_plugin_notification::{NotificationExt, PermissionState};

use crate::model::{self, Alert, AlertCard, Device, DeviceView, Level};
use crate::monitor::{Monitor, Update};
use crate::settings::Settings;
use crate::{commands, tray, windows_ui};

/// Poll interval in demo mode (one demo drain step).
pub const DEMO_INTERVAL: Duration = Duration::from_secs(3);

/// Everything the app knows, behind one lock. Never hold the lock while calling
/// into the tray or windows: those calls may wait for the main thread.
pub struct State {
    pub settings: Settings,
    /// Where settings are saved; `None` if the OS gave no config folder.
    pub settings_path: Option<PathBuf>,
    pub monitor: Monitor,
    /// Lowest first.
    pub devices: Vec<DeviceView>,
    /// Why the last read failed, shown instead of the device list.
    pub error: Option<String>,
    /// `false` until the first read finished.
    pub has_read: bool,
    /// `--interval` or demo mode; wins over the saved setting.
    pub interval_override: Option<Duration>,
    /// Running with `--demo`.
    pub demo: bool,
    /// Open alert cards, oldest first (they stack in this order).
    pub cards: Vec<Card>,
    /// Whether the OS lets us notify. `None` until the first notification asks.
    /// Asked once per run; a denial is remembered and never re-asked.
    pub notifications_allowed: Option<bool>,
}

/// An open alert card and the alert it shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// Window label, `alert-<sanitized device id>`.
    pub label: String,
    pub alert: Alert,
}

/// What the main window shows: `get_state`'s answer and the `devices-updated` payload.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub devices: Vec<DeviceView>,
    pub settings: Settings,
    pub error: Option<String>,
    pub has_read: bool,
    pub paused: bool,
    pub demo: bool,
    /// `std::env::consts::OS`: `linux`, `macos` or `windows`.
    pub platform: &'static str,
}

impl State {
    pub fn new(settings: Settings, settings_path: Option<PathBuf>, monitor: Monitor) -> Self {
        Self {
            settings,
            settings_path,
            monitor,
            devices: Vec::new(),
            error: None,
            has_read: false,
            interval_override: None,
            demo: false,
            cards: Vec::new(),
            notifications_allowed: None,
        }
    }

    pub fn card(&self, label: &str) -> Option<&Card> {
        self.cards.iter().find(|card| card.label == label)
    }

    /// Brings open cards up to date with the latest levels and estimates. Returns
    /// the cards whose text changed, for an `alert-updated` push.
    pub fn refresh_cards(&mut self) -> Vec<(String, AlertCard)> {
        let mut changed = Vec::new();
        for card in &mut self.cards {
            let Some(view) = self
                .devices
                .iter()
                .find(|v| v.device.id == card.alert.device_id)
            else {
                continue; // disconnected: keep the last known text
            };
            let Some(battery) = view.effective else {
                continue;
            };
            if (battery, view.minutes_left) != (card.alert.battery, card.alert.minutes_left) {
                card.alert.battery = battery;
                card.alert.minutes_left = view.minutes_left;
                changed.push((card.label.clone(), AlertCard::from(&card.alert)));
            }
        }
        changed
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            devices: self.devices.clone(),
            settings: self.settings.clone(),
            error: self.error.clone(),
            has_read: self.has_read,
            paused: self.monitor.paused_until().is_some(),
            demo: self.demo,
            platform: std::env::consts::OS,
        }
    }

    pub fn poll_interval(&self) -> Duration {
        self.interval_override
            .unwrap_or_else(|| Duration::from_secs(self.settings.interval_secs.into()))
    }

    /// Takes the result of one backend read. Returns the monitor's decisions and
    /// whether anything a window would show changed.
    pub fn apply(&mut self, read: anyhow::Result<Vec<Device>>) -> (Update, bool) {
        let (devices, error) = match read {
            Ok(devices) => (devices, None),
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        };
        let th = self.settings.thresholds();
        let update = self.monitor.update(&devices, th);

        let mut views: Vec<DeviceView> = devices
            .into_iter()
            .map(|d| {
                let minutes = self.monitor.minutes_left(&d.id);
                DeviceView::new(d, th, minutes)
            })
            .collect();
        model::sort_lowest_first(&mut views);

        let changed = !self.has_read || views != self.devices || error != self.error;
        self.devices = views;
        self.error = error;
        self.has_read = true;
        (update, changed)
    }
}

/// The managed Tauri state.
pub struct AppState {
    state: Mutex<State>,
    refresh_tx: mpsc::Sender<()>,
    /// Set by *Refresh now*, taken by the next read.
    user_refresh: AtomicBool,
}

impl AppState {
    /// Returns the state and the receiving end of the refresh channel for [`start`].
    pub fn new(state: State) -> (Self, mpsc::Receiver<()>) {
        // Capacity 1: refresh requests that arrive while one is pending coalesce.
        let (refresh_tx, refresh_rx) = mpsc::channel(1);
        let app_state = Self {
            state: Mutex::new(state),
            refresh_tx,
            user_refresh: AtomicBool::new(false),
        };
        (app_state, refresh_rx)
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask the service to read the devices now, e.g. after a settings change.
    pub fn request_refresh(&self) {
        let _ = self.refresh_tx.try_send(());
    }

    /// *Refresh now*: like [`request_refresh`](Self::request_refresh), and the read
    /// may also do the expensive work a backend otherwise rate-limits.
    pub fn request_user_refresh(&self) {
        self.user_refresh.store(true, Ordering::Relaxed);
        self.request_refresh();
    }

    /// What the next read should know.
    fn read_request(&self) -> ReadRequest {
        ReadRequest {
            user: self.user_refresh.swap(false, Ordering::Relaxed),
            system_profiler: self.lock().settings.macos_system_profiler,
        }
    }
}

/// Spawns the service loop on Tauri's async runtime.
pub fn start(app: AppHandle, backend: Arc<dyn Backend>, refresh_rx: mpsc::Receiver<()>) {
    tauri::async_runtime::spawn(run(app, backend, refresh_rx));
}

async fn run(app: AppHandle, backend: Arc<dyn Backend>, mut refresh_rx: mpsc::Receiver<()>) {
    let mut changes = backend.subscribe();
    loop {
        tick(&app, &backend).await;

        let interval = app.state::<AppState>().lock().poll_interval();
        let mut changes_closed = false;
        tokio::select! {
            () = tokio::time::sleep(interval) => {}
            request = refresh_rx.recv() => {
                if request.is_none() {
                    return; // AppState dropped: the app is shutting down
                }
            }
            open = next_change(&mut changes) => changes_closed = !open,
        }
        if changes_closed {
            // The backend stopped sending events; keep polling.
            changes = None;
        }
    }
}

/// Waits for the next backend change event. Returns `false` when the channel closed;
/// never resolves when the backend has no events.
async fn next_change(changes: &mut Option<mpsc::Receiver<()>>) -> bool {
    match changes {
        Some(rx) => rx.recv().await.is_some(),
        None => std::future::pending().await,
    }
}

async fn tick(app: &AppHandle, backend: &Arc<dyn Backend>) {
    let reader = Arc::clone(backend);
    let request = app.state::<AppState>().read_request();
    let read = tauri::async_runtime::spawn_blocking(move || reader.read(&request))
        .await
        .unwrap_or_else(|e| {
            Err(anyhow::anyhow!(
                "the battery reader stopped unexpectedly: {e}"
            ))
        });

    let (update, changed, card_updates, settings) = {
        let state = app.state::<AppState>();
        let mut st = state.lock();
        let (update, changed) = st.apply(read);
        let card_updates = st.refresh_cards();
        (update, changed, card_updates, st.settings.clone())
    };

    tray::refresh(app);
    if changed {
        commands::emit_devices_updated(app);
    }
    for device_id in &update.resolved {
        windows_ui::close_alert_card(app, device_id);
    }
    for (label, card) in card_updates {
        commands::emit_alert_updated(app, &label, &card);
    }
    for alert in &update.alerts {
        raise(app, alert, &settings);
    }
}

/// Notification for every alert; on-screen card for critical ones. Each respects
/// its setting.
fn raise(app: &AppHandle, alert: &Alert, settings: &Settings) {
    if settings.notifications && notifications_allowed(app) {
        let shown = app
            .notification()
            .builder()
            .title(alert.notification_title())
            .body(alert.notification_body())
            .show();
        if let Err(e) = shown {
            eprintln!("notifications: cannot show one: {e}");
        }
    }
    if settings.popup && alert.level == Level::Critical {
        windows_ui::show_alert_card(app, alert);
    }
}

/// Asks the OS once per run and remembers the answer. Desktop OSes don't prompt
/// apps (the plugin reports `Granted`); the user controls notifications in the OS
/// settings, and our own toggle lives in Settings.
fn notifications_allowed(app: &AppHandle) -> bool {
    if let Some(allowed) = app.state::<AppState>().lock().notifications_allowed {
        return allowed;
    }
    let notification = app.notification();
    let allowed = match notification.permission_state() {
        Ok(PermissionState::Granted) => true,
        Ok(PermissionState::Prompt | PermissionState::PromptWithRationale) => matches!(
            notification.request_permission(),
            Ok(PermissionState::Granted)
        ),
        Ok(PermissionState::Denied) | Err(_) => false,
    };
    if !allowed {
        eprintln!("notifications: not allowed by the OS; won't ask again this run");
    }
    app.state::<AppState>().lock().notifications_allowed = Some(allowed);
    allowed
}

#[cfg(test)]
mod tests {
    use std::sync::Arc as StdArc;

    use super::*;
    use crate::model::Level;

    fn state() -> (State, StdArc<Mutex<f64>>) {
        let time = StdArc::new(Mutex::new(1_800_000_000.0));
        let t = StdArc::clone(&time);
        let monitor = Monitor::new(move || *t.lock().unwrap());
        (State::new(Settings::default(), None, monitor), time)
    }

    fn mouse(b: u8) -> Device {
        Device::new("m", "Mouse", Some(b), "test")
    }

    #[test]
    fn apply_sorts_devices_and_reports_alerts() {
        let (mut st, _) = state();
        let kb = Device::new("k", "Keyboard", Some(72), "test");
        let (update, changed) = st.apply(Ok(vec![kb, mouse(18)]));
        assert!(changed);
        assert_eq!(update.alerts.len(), 1);
        assert_eq!(update.alerts[0].level, Level::Low);
        let names: Vec<_> = st.devices.iter().map(|v| v.device.name.as_str()).collect();
        assert_eq!(names, ["Mouse", "Keyboard"]);
    }

    #[test]
    fn apply_reports_unchanged_data() {
        let (mut st, _) = state();
        assert!(st.apply(Ok(vec![mouse(50)])).1);
        assert!(!st.apply(Ok(vec![mouse(50)])).1);
        assert!(st.apply(Ok(vec![mouse(49)])).1);
    }

    #[test]
    fn first_read_counts_as_a_change_even_when_empty() {
        let (mut st, _) = state();
        assert!(st.apply(Ok(vec![])).1);
        assert!(st.has_read);
        assert!(!st.apply(Ok(vec![])).1);
    }

    #[test]
    fn errors_clear_devices_and_are_kept_until_a_good_read() {
        let (mut st, _) = state();
        st.apply(Ok(vec![mouse(50)]));
        let (_, changed) = st.apply(Err(anyhow::anyhow!("Bluetooth service not available")));
        assert!(changed);
        assert!(st.devices.is_empty());
        assert_eq!(st.error.as_deref(), Some("Bluetooth service not available"));

        assert!(st.apply(Ok(vec![mouse(50)])).1);
        assert_eq!(st.error, None);
    }

    #[test]
    fn views_carry_the_estimate() {
        let (mut st, time) = state();
        for (i, level) in [50, 49, 48].into_iter().enumerate() {
            if i > 0 {
                *time.lock().unwrap() += 60.0;
            }
            st.apply(Ok(vec![mouse(level)]));
        }
        assert_eq!(st.devices[0].minutes_left, Some(48.0));
    }

    #[test]
    fn snapshot_reflects_the_state() {
        let (mut st, _) = state();
        st.demo = true;
        st.apply(Ok(vec![mouse(18)]));
        st.monitor.pause_all(60.0);
        let snap = serde_json::to_value(st.snapshot()).unwrap();
        assert_eq!(snap["devices"][0]["name"], "Mouse");
        assert_eq!(snap["devices"][0]["level"], "low");
        assert_eq!(snap["settings"]["lowThreshold"], 20);
        assert_eq!(snap["hasRead"], true);
        assert_eq!(snap["paused"], true);
        assert_eq!(snap["demo"], true);
        assert_eq!(snap["platform"], std::env::consts::OS);
        assert!(snap["error"].is_null());
    }

    fn open_card(st: &mut State, battery: u8) {
        st.cards.push(Card {
            label: "alert-m".into(),
            alert: Alert {
                device_id: "m".into(),
                device_name: "Mouse".into(),
                level: Level::Critical,
                battery,
                minutes_left: None,
            },
        });
    }

    #[test]
    fn open_cards_follow_the_level() {
        let (mut st, _) = state();
        open_card(&mut st, 8);
        st.apply(Ok(vec![mouse(8)]));
        assert!(st.refresh_cards().is_empty());

        st.apply(Ok(vec![mouse(6)]));
        let changed = st.refresh_cards();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, "alert-m");
        assert_eq!(changed[0].1.battery, 6);
        assert_eq!(
            changed[0].1.message,
            "6 % left. It will switch off soon. Plug it in now."
        );
        assert_eq!(st.card("alert-m").unwrap().alert.battery, 6);
    }

    #[test]
    fn open_cards_pick_up_the_estimate() {
        let (mut st, time) = state();
        open_card(&mut st, 10);
        for (i, level) in [10, 9, 8].into_iter().enumerate() {
            if i > 0 {
                *time.lock().unwrap() += 60.0;
            }
            st.apply(Ok(vec![mouse(level)]));
            st.refresh_cards();
        }
        let card = &st.card("alert-m").unwrap().alert;
        assert_eq!((card.battery, card.minutes_left), (8, Some(8.0)));
    }

    #[test]
    fn cards_of_disconnected_devices_keep_their_text() {
        let (mut st, _) = state();
        open_card(&mut st, 8);
        st.apply(Ok(vec![]));
        assert!(st.refresh_cards().is_empty());
        assert_eq!(st.card("alert-m").unwrap().alert.battery, 8);
        assert!(st.card("alert-x").is_none());
    }

    #[test]
    fn interval_override_wins_over_settings() {
        let (mut st, _) = state();
        assert_eq!(st.poll_interval(), Duration::from_secs(120));
        st.interval_override = Some(DEMO_INTERVAL);
        assert_eq!(st.poll_interval(), DEMO_INTERVAL);
    }
}
