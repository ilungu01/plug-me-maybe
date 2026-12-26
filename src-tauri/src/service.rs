//! The core loop: sources → monitor → tray, island, notifications and alert cards.
//!
//! One async task waits on whichever comes first: the poll timer, a *Refresh now*
//! request, or a change event from a source. Each wake-up reads every source (on a
//! blocking thread, see [`Sources::read`]), feeds the monitor, and updates the tray
//! only if what it shows changed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;

use crate::backends::{Problem, ReadRequest, Reading, SourceKind, Sources};
use tauri_plugin_notification::{NotificationExt, PermissionState};

use crate::island::{Island, IslandInfo};
use crate::model::{self, Alert, AlertCard, Charge, Coarse, Device, DeviceView, Level};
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
    /// In display order ([`model::sort_for_display`]).
    pub devices: Vec<DeviceView>,
    /// What went wrong in the last reading, per source. A failing source doesn't
    /// hide the devices of the others.
    pub problems: Vec<Problem>,
    /// `false` until the first read finished.
    pub has_read: bool,
    /// `--interval` or demo mode; wins over the saved setting.
    pub interval_override: Option<Duration>,
    /// Running with `--demo`.
    pub demo: bool,
    /// What the registered sources read. The page shows a section's empty state only
    /// when a source reads that section.
    pub sources: Vec<SourceKind>,
    /// Open alert cards, oldest first (they stack in this order).
    pub cards: Vec<Card>,
    /// Whether the OS lets us notify. `None` until the first notification asks.
    /// Asked once per run; a denial is remembered and never re-asked.
    pub notifications_allowed: Option<bool>,
    /// The island's state machine, and what its page is told while it exists.
    pub island: Island,
    /// When the devices were last read.
    pub checked_at: Option<Instant>,
}

/// What the pill says for a few seconds (`pill-moment`): a battery that turned low or
/// critical, or a device that started charging. The same rules as alerts decide.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Moment {
    pub device_id: String,
    pub name: String,
    pub kind: MomentKind,
    /// The effective level; `None` when the device reports none.
    pub battery: Option<u8>,
    /// Set when the device reports its level only as a word.
    pub coarse: Option<Coarse>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MomentKind {
    Low,
    Critical,
    Charging,
    /// Put on power already full.
    Charged,
}

/// What a device page shows besides the device's row: `device_details`' answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDetails {
    /// `[seconds ago, level]`, oldest first, over the last day: at most one a minute,
    /// and the latest reading last. In the monitor's time, 60× faster in demo mode.
    pub history: Vec<(f64, u8)>,
    /// Seconds until a snoozed reminder may come back, in the monitor's time.
    pub snoozed_for: Option<f64>,
    /// Seconds since the devices were last read.
    pub checked_ago: Option<f64>,
}

/// An open alert card and the alert it shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// Window label, `alert-<sanitized device id>`.
    pub label: String,
    pub alert: Alert,
}

/// What the island shows: `get_state`'s answer and the `devices-updated` payload.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub devices: Vec<DeviceView>,
    pub settings: Settings,
    pub problems: Vec<Problem>,
    pub has_read: bool,
    pub paused: bool,
    pub demo: bool,
    /// `std::env::consts::OS`: `linux`, `macos` or `windows`.
    pub platform: &'static str,
    /// How the island is drawn; `None` while it doesn't exist.
    pub island: Option<IslandInfo>,
    /// What the registered sources read: `usb`, `bluetooth`, or `demo` for both.
    pub sources: Vec<SourceKind>,
}

impl State {
    pub fn new(settings: Settings, settings_path: Option<PathBuf>, monitor: Monitor) -> Self {
        Self {
            settings,
            settings_path,
            monitor,
            devices: Vec::new(),
            problems: Vec::new(),
            has_read: false,
            interval_override: None,
            demo: false,
            sources: Vec::new(),
            cards: Vec::new(),
            notifications_allowed: None,
            island: Island::default(),
            checked_at: None,
        }
    }

    /// What the pill should say about this update, if the user wants it to: each
    /// alert, then each device that started charging.
    pub fn moments(&self, update: &Update) -> Vec<Moment> {
        if !self.settings.pill_moments {
            return Vec::new();
        }
        let alerts = update.alerts.iter().map(|alert| Moment {
            device_id: alert.device_id.clone(),
            name: alert.device_name.clone(),
            kind: if alert.level == Level::Critical {
                MomentKind::Critical
            } else {
                MomentKind::Low
            },
            battery: Some(alert.battery),
            coarse: alert.coarse,
        });
        let charging = update.charging_started.iter().filter_map(|id| {
            let view = self.devices.iter().find(|view| &view.device.id == id)?;
            Some(Moment {
                device_id: id.clone(),
                name: view.device.name.clone(),
                kind: if view.charge == Some(Charge::Full) {
                    MomentKind::Charged
                } else {
                    MomentKind::Charging
                },
                battery: view.effective,
                coarse: view.device.coarse,
            })
        });
        alerts.chain(charging).collect()
    }

    pub fn device_details(&self, id: &str) -> DeviceDetails {
        DeviceDetails {
            history: self.monitor.history(id),
            snoozed_for: self.monitor.snoozed_for(id),
            checked_ago: self.checked_at.map(|at| at.elapsed().as_secs_f64()),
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
            problems: self.problems.clone(),
            has_read: self.has_read,
            paused: self.monitor.paused_until().is_some(),
            demo: self.demo,
            platform: std::env::consts::OS,
            island: self.island.info,
            sources: self.sources.clone(),
        }
    }

    pub fn poll_interval(&self) -> Duration {
        self.interval_override
            .unwrap_or_else(|| Duration::from_secs(self.settings.interval_secs.into()))
    }

    /// Takes one reading of every source. Returns the monitor's decisions and whether
    /// anything a window would show changed.
    pub fn apply(&mut self, reading: Reading) -> (Update, bool) {
        let th = self.settings.thresholds();
        // A level reported as a word counts as the % it stands for (PLAN §3.1).
        let devices: Vec<Device> = reading
            .devices
            .into_iter()
            .map(|d| d.resolve_coarse(th))
            .collect();
        let muted = &self.settings.muted_devices;
        self.monitor.set_muted(muted);
        let update = self.monitor.update(&devices, th);

        let views: Vec<DeviceView> = devices
            .into_iter()
            .map(|d| {
                let minutes = self.monitor.minutes_left(&d.id);
                let inferred = self.monitor.inferred_charging(&d.id);
                let mut view = DeviceView::new(d, th, minutes, inferred);
                view.muted = muted.contains(&view.device.id);
                view
            })
            .collect();
        let views = model::sort_for_display(views);

        let changed = !self.has_read || views != self.devices || reading.problems != self.problems;
        self.devices = views;
        self.problems = reading.problems;
        self.has_read = true;
        self.checked_at = Some(Instant::now());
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
        let settings = &self.lock().settings;
        ReadRequest {
            user: self.user_refresh.swap(false, Ordering::Relaxed),
            show_built_in: settings.show_built_in,
        }
    }
}

/// Spawns the service loop on Tauri's async runtime.
pub fn start(app: AppHandle, sources: Arc<Sources>, refresh_rx: mpsc::Receiver<()>) {
    tauri::async_runtime::spawn(run(app, sources, refresh_rx));
}

async fn run(app: AppHandle, sources: Arc<Sources>, mut refresh_rx: mpsc::Receiver<()>) {
    let mut changes = sources.subscribe();
    loop {
        tick(&app, &sources).await;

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
            // The sources stopped sending events; keep polling.
            changes = None;
        }
    }
}

/// Waits for the next change event from a source. Returns `false` when the channel
/// closed; never resolves when no source sends events.
async fn next_change(changes: &mut Option<mpsc::Receiver<()>>) -> bool {
    match changes {
        Some(rx) => rx.recv().await.is_some(),
        None => std::future::pending().await,
    }
}

async fn tick(app: &AppHandle, sources: &Arc<Sources>) {
    let reader = Arc::clone(sources);
    let request = app.state::<AppState>().read_request();
    let reading = tauri::async_runtime::spawn_blocking(move || reader.read(&request))
        .await
        .unwrap_or_else(|e| {
            Reading::failed(
                sources,
                &format!("The device reader stopped unexpectedly ({e})."),
            )
        });

    let (update, changed, card_updates, settings, moments) = {
        let state = app.state::<AppState>();
        let mut st = state.lock();
        let (update, changed) = st.apply(reading);
        let card_updates = st.refresh_cards();
        let moments = st.moments(&update);
        (update, changed, card_updates, st.settings.clone(), moments)
    };

    tray::refresh(app);
    if changed {
        commands::emit_devices_updated(app);
    }
    // After the snapshot, so the page knows the devices it names.
    if !moments.is_empty() {
        commands::emit_pill_moments(app, &moments);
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
    use crate::backends::SourceKind;
    use crate::model::{Coarse, Level};

    fn state() -> (State, StdArc<Mutex<f64>>) {
        let time = StdArc::new(Mutex::new(1_800_000_000.0));
        let t = StdArc::clone(&time);
        let monitor = Monitor::new(move || *t.lock().unwrap());
        (State::new(Settings::default(), None, monitor), time)
    }

    fn mouse(b: u8) -> Device {
        Device::new("m", "Mouse", Some(b), "test")
    }

    /// A reading where every source worked.
    fn ok(devices: Vec<Device>) -> Reading {
        Reading {
            devices,
            problems: Vec::new(),
        }
    }

    fn problem(source: SourceKind, message: &str) -> Problem {
        Problem {
            source,
            message: message.into(),
        }
    }

    #[test]
    fn moments_name_alerts_then_charging_unless_turned_off() {
        let (mut st, time) = state();
        let earbuds = |b, charge| Device::new("e", "Earbuds", Some(b), "test").charge(charge);
        st.apply(ok(vec![mouse(50), earbuds(40, Charge::NotCharging)]));
        *time.lock().unwrap() += 60.0;
        let (update, _) = st.apply(ok(vec![mouse(8), earbuds(40, Charge::Charging)]));
        let moments = st.moments(&update);
        assert_eq!(
            moments,
            [
                Moment {
                    device_id: "m".into(),
                    name: "Mouse".into(),
                    kind: MomentKind::Critical,
                    battery: Some(8),
                    coarse: None,
                },
                Moment {
                    device_id: "e".into(),
                    name: "Earbuds".into(),
                    kind: MomentKind::Charging,
                    battery: Some(40),
                    coarse: None,
                },
            ]
        );
        let json = serde_json::to_value(&moments[0]).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "deviceId": "m", "name": "Mouse", "kind": "critical", "battery": 8, "coarse": null,
            })
        );
        st.settings.pill_moments = false;
        assert!(st.moments(&update).is_empty());
    }

    #[test]
    fn a_device_put_on_power_full_is_charged() {
        let (mut st, time) = state();
        let pad = |charge| Device::new("p", "Pad", Some(100), "test").charge(charge);
        st.apply(ok(vec![pad(Charge::NotCharging)]));
        *time.lock().unwrap() += 60.0;
        let (update, _) = st.apply(ok(vec![pad(Charge::Full)]));
        let moments = st.moments(&update);
        assert_eq!(moments.len(), 1);
        assert_eq!(moments[0].kind, MomentKind::Charged);
    }

    #[test]
    fn a_muted_device_is_marked_and_raises_no_alert() {
        let (mut st, _) = state();
        st.settings.set_muted("m", true);
        let (update, changed) = st.apply(ok(vec![mouse(8)]));
        assert!(changed);
        assert!(update.alerts.is_empty());
        assert!(st.devices[0].muted);
        assert_eq!(st.devices[0].level, Some(Level::Critical));

        // Unmuted: the next reading warns, and the view changes.
        st.settings.set_muted("m", false);
        let (update, changed) = st.apply(ok(vec![mouse(8)]));
        assert!(changed);
        assert_eq!(update.alerts.len(), 1);
        assert!(!st.devices[0].muted);
    }

    #[test]
    fn device_details_give_the_history_and_snooze() {
        let (mut st, time) = state();
        assert_eq!(
            st.device_details("m"),
            DeviceDetails {
                history: Vec::new(),
                snoozed_for: None,
                checked_ago: None,
            }
        );
        st.apply(ok(vec![mouse(9)]));
        *time.lock().unwrap() += 120.0;
        st.apply(ok(vec![mouse(8)]));
        st.monitor.snooze("m", 1800.0);
        let details = st.device_details("m");
        assert_eq!(details.history, [(120.0, 9), (0.0, 8)]);
        assert_eq!(details.snoozed_for, Some(1800.0));
        assert!(details.checked_ago.is_some_and(|ago| ago < 5.0));
        // As the page reads it: `[seconds ago, level]` pairs.
        let json = serde_json::to_value(&details).unwrap();
        assert_eq!(json["history"], serde_json::json!([[120.0, 9], [0.0, 8]]));
        assert_eq!(json["snoozedFor"], 1800.0);
    }

    #[test]
    fn apply_sorts_devices_and_reports_alerts() {
        let (mut st, _) = state();
        let kb = Device::new("k", "Keyboard", Some(72), "test");
        let webcam = Device::new("w", "Webcam", None, "test").usb();
        let (update, changed) = st.apply(ok(vec![kb, mouse(18), webcam]));
        assert!(changed);
        assert_eq!(update.alerts.len(), 1);
        assert_eq!(update.alerts[0].level, Level::Low);
        // The USB section first, then Bluetooth, lowest battery first.
        let names: Vec<_> = st.devices.iter().map(|v| v.device.name.as_str()).collect();
        assert_eq!(names, ["Webcam", "Mouse", "Keyboard"]);
    }

    #[test]
    fn apply_reports_unchanged_data() {
        let (mut st, _) = state();
        assert!(st.apply(ok(vec![mouse(50)])).1);
        assert!(!st.apply(ok(vec![mouse(50)])).1);
        assert!(st.apply(ok(vec![mouse(49)])).1);
    }

    #[test]
    fn first_read_counts_as_a_change_even_when_empty() {
        let (mut st, _) = state();
        assert!(st.apply(ok(vec![])).1);
        assert!(st.has_read);
        assert!(!st.apply(ok(vec![])).1);
    }

    #[test]
    fn problems_keep_the_other_devices_and_last_until_a_good_read() {
        let (mut st, _) = state();
        st.apply(ok(vec![mouse(50)]));
        let webcam = Device::new("w", "Webcam", None, "test").usb();
        let failed = problem(SourceKind::Bluetooth, "Bluetooth service not available");
        let (_, changed) = st.apply(Reading {
            devices: vec![webcam],
            problems: vec![failed.clone()],
        });
        assert!(changed);
        let names: Vec<_> = st.devices.iter().map(|v| v.device.name.as_str()).collect();
        assert_eq!(names, ["Webcam"]);
        assert_eq!(st.problems, [failed]);

        assert!(st.apply(ok(vec![mouse(50)])).1);
        assert!(st.problems.is_empty());
    }

    #[test]
    fn a_changed_problem_counts_as_a_change() {
        let (mut st, _) = state();
        let reading = |message: &str| Reading {
            devices: Vec::new(),
            problems: vec![problem(SourceKind::Bluetooth, message)],
        };
        st.apply(reading("off"));
        assert!(!st.apply(reading("off")).1);
        assert!(st.apply(reading("gone")).1);
    }

    #[test]
    fn coarse_levels_show_as_their_word_and_alert() {
        let (mut st, _) = state();
        let keyboard = |coarse: Coarse| Device::new("k", "MX Keys", None, "test").coarse(coarse);
        let (update, _) = st.apply(ok(vec![keyboard(Coarse::Normal)]));
        assert!(update.alerts.is_empty());
        assert_eq!(st.devices[0].effective, Some(100));

        let (update, _) = st.apply(ok(vec![keyboard(Coarse::Critical)]));
        assert_eq!(update.alerts[0].level, Level::Critical);
        let view = &st.devices[0];
        assert_eq!(view.device.coarse, Some(Coarse::Critical));
        assert_eq!(view.effective, Some(st.settings.critical_threshold));
        assert_eq!(view.minutes_left, None);
    }

    #[test]
    fn views_carry_the_estimate() {
        let (mut st, time) = state();
        for (i, level) in [50, 49, 48].into_iter().enumerate() {
            if i > 0 {
                *time.lock().unwrap() += 60.0;
            }
            st.apply(ok(vec![mouse(level)]));
        }
        assert_eq!(st.devices[0].minutes_left, Some(48.0));
    }

    #[test]
    fn snapshot_reflects_the_state() {
        let (mut st, _) = state();
        st.demo = true;
        st.apply(Reading {
            devices: vec![mouse(18)],
            problems: vec![problem(SourceKind::Usb, "Couldn't list USB devices")],
        });
        st.monitor.pause_all(60.0);
        let snap = serde_json::to_value(st.snapshot()).unwrap();
        assert_eq!(snap["devices"][0]["name"], "Mouse");
        assert_eq!(snap["devices"][0]["level"], "low");
        assert_eq!(snap["devices"][0]["depth"], 0);
        assert_eq!(snap["settings"]["lowThreshold"], 20);
        assert_eq!(snap["hasRead"], true);
        assert_eq!(snap["paused"], true);
        assert_eq!(snap["demo"], true);
        assert_eq!(snap["platform"], std::env::consts::OS);
        assert_eq!(
            snap["problems"],
            serde_json::json!([{ "source": "usb", "message": "Couldn't list USB devices" }])
        );
        assert!(snap.get("error").is_none());
        // No island open: nothing to draw.
        assert_eq!(snap["island"], serde_json::Value::Null);

        // No source registered: the page shows no empty state.
        assert_eq!(snap["sources"], serde_json::json!([]));

        st.island.info = Some(crate::island::IslandInfo::window());
        st.sources = vec![SourceKind::Bluetooth, SourceKind::Usb];
        let snap = serde_json::to_value(st.snapshot()).unwrap();
        assert_eq!(snap["island"]["mode"], "window");
        assert_eq!(snap["sources"], serde_json::json!(["bluetooth", "usb"]));
    }

    fn open_card(st: &mut State, battery: u8) {
        st.cards.push(Card {
            label: "alert-m".into(),
            alert: Alert {
                device_id: "m".into(),
                device_name: "Mouse".into(),
                level: Level::Critical,
                battery,
                coarse: None,
                minutes_left: None,
            },
        });
    }

    #[test]
    fn open_cards_follow_the_level() {
        let (mut st, _) = state();
        open_card(&mut st, 8);
        st.apply(ok(vec![mouse(8)]));
        assert!(st.refresh_cards().is_empty());

        st.apply(ok(vec![mouse(6)]));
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
            st.apply(ok(vec![mouse(level)]));
            st.refresh_cards();
        }
        let card = &st.card("alert-m").unwrap().alert;
        assert_eq!((card.battery, card.minutes_left), (8, Some(8.0)));
    }

    #[test]
    fn cards_of_disconnected_devices_keep_their_text() {
        let (mut st, _) = state();
        open_card(&mut st, 8);
        st.apply(ok(vec![]));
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
