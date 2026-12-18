//! The core loop: backend → monitor → tray (and, from later phases, the window,
//! notifications and alert cards).
//!
//! One async task waits on whichever comes first: the poll timer, a *Refresh now*
//! request, or a change event from the backend. Each wake-up reads the devices on a
//! blocking thread, feeds the monitor, and updates the tray only if what it shows
//! changed.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;

use crate::backends::Backend;
use crate::model::{self, Device, DeviceView};
use crate::monitor::{Monitor, Update};
use crate::settings::Settings;
use crate::{commands, tray};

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
        }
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
}

impl AppState {
    /// Returns the state and the receiving end of the refresh channel for [`start`].
    pub fn new(state: State) -> (Self, mpsc::Receiver<()>) {
        // Capacity 1: refresh requests that arrive while one is pending coalesce.
        let (refresh_tx, refresh_rx) = mpsc::channel(1);
        let app_state = Self {
            state: Mutex::new(state),
            refresh_tx,
        };
        (app_state, refresh_rx)
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ask the service to read the devices now.
    pub fn request_refresh(&self) {
        let _ = self.refresh_tx.try_send(());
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
    let read = tauri::async_runtime::spawn_blocking(move || reader.read())
        .await
        .unwrap_or_else(|e| {
            Err(anyhow::anyhow!(
                "the battery reader stopped unexpectedly: {e}"
            ))
        });

    let (update, changed) = app.state::<AppState>().lock().apply(read);

    tray::refresh(app);
    if changed {
        commands::emit_devices_updated(app);
    }
    // Phase 5: notifications and alert cards for `update.alerts` / `update.resolved`.
    for alert in &update.alerts {
        eprintln!(
            "alert: {} at {} % ({:?}){}",
            alert.device_name,
            alert.battery,
            alert.level,
            alert
                .minutes_left
                .map(|m| format!(", {} left", crate::monitor::format_time_left(m)))
                .unwrap_or_default()
        );
    }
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

    #[test]
    fn interval_override_wins_over_settings() {
        let (mut st, _) = state();
        assert_eq!(st.poll_interval(), Duration::from_secs(120));
        st.interval_override = Some(DEMO_INTERVAL);
        assert_eq!(st.poll_interval(), DEMO_INTERVAL);
    }
}
