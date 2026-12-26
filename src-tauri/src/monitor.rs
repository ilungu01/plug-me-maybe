//! Pure alert logic and the time-left estimator (docs/PLAN-v1.md §1).
//!
//! No I/O and no Tauri: the service feeds it device lists, and it answers with the
//! alerts to raise. Time comes from an injectable [`Clock`] so tests are deterministic
//! and demo mode can run time 60× faster.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{Alert, Charge, Device, Level, Thresholds};

/// Re-arm margin in percent: an alert level is cleared only once the battery is this
/// far above the threshold, so a level wobbling around a threshold doesn't re-alert.
pub const HYSTERESIS: u8 = 5;
/// Samples kept per device for the estimator.
pub const HISTORY_CAP: usize = 240;
/// A rise of more than this many percent means the device is charging: history resets.
const CHARGE_JUMP: f64 = 2.0;
/// For a device that doesn't say whether it charges: it counts as charging after this
/// many rises in a row with no drop, more than [`CHARGE_JUMP`] in all. One rise isn't
/// enough: a level estimated from the voltage can recover a little at rest, and one
/// given in steps can flip between two of them.
const CHARGE_RISES: u32 = 2;
/// ...and while its last rise is recent: at most this old,
const CHARGE_HOLD_MIN_SECS: f64 = 600.0;
/// ...or one and a half times the time between its last two rises when that's longer
/// (a level given in 10 % steps rises seldom), up to this. A level that has stopped
/// rising may be full, or off the charger. A rise after a longer gap starts a new climb.
const CHARGE_HOLD_MAX_SECS: f64 = 1800.0;
/// Only samples this recent feed the estimate.
const ESTIMATE_WINDOW_SECS: f64 = 3600.0;
const ESTIMATE_MIN_SAMPLES: usize = 3;
const ESTIMATE_MIN_SPAN_SECS: f64 = 120.0;
/// Slopes (percent per second) above this count as "not draining": no estimate.
const FLAT_SLOPE: f64 = -1e-6;
/// State of a device that hasn't been reported for this long is dropped.
const FORGET_AFTER_SECS: f64 = 24.0 * 3600.0;
/// The battery log the device page charts: at most one level a minute,
const LOG_STEP_SECS: f64 = 60.0;
/// ...kept for a day.
const LOG_SPAN_SECS: f64 = 24.0 * 3600.0;

/// Source of "now", in seconds. Only differences matter.
pub trait Clock: Send + Sync {
    fn now(&self) -> f64;
}

impl<F> Clock for F
where
    F: Fn() -> f64 + Send + Sync,
{
    fn now(&self) -> f64 {
        self()
    }
}

/// Wall-clock time. Wall time (not a monotonic `Instant`) keeps snoozes correct across
/// system sleep, where macOS stops the monotonic clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        unix_now()
    }
}

/// Wall-clock time sped up by `factor` from the moment it was created (demo mode).
pub struct ScaledClock {
    start: f64,
    factor: f64,
}

impl ScaledClock {
    pub fn new(factor: f64) -> Self {
        Self {
            start: unix_now(),
            factor,
        }
    }
}

impl Clock for ScaledClock {
    fn now(&self) -> f64 {
        self.start + (unix_now() - self.start) * self.factor
    }
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// What one [`Monitor::update`] decided.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Update {
    /// New alerts to raise, in the order the devices were given.
    pub alerts: Vec<Alert>,
    /// Ids of devices whose critical alert is over because the battery recovered
    /// (re-armed past the hysteresis margin). Their alert cards should close.
    pub resolved: Vec<String>,
    /// Ids of devices that started charging since the last update, for the pill to
    /// say so. Like alerts, none while alerts are paused or for a muted device; and
    /// none for a device that wasn't there at the last update: one connected already
    /// charging was connected, not plugged in.
    pub charging_started: Vec<String>,
}

#[derive(Debug, Default)]
struct DeviceState {
    /// Highest level already alerted.
    alerted: Level,
    snoozed_until: Option<f64>,
    /// `(time, level)` samples, oldest first.
    history: VecDeque<(f64, f64)>,
    last_seen: f64,
    /// The last `(time, level)` recorded, kept when the history resets.
    last_level: Option<(f64, f64)>,
    /// The level climbing without a drop, if it is.
    climb: Option<Climb>,
    /// Whether it was charging at the last update, as it said or as inferred.
    charging: bool,
    /// Whether it was charging or muted at the last update: either way it had no card.
    quiet: bool,
    /// `(time, level)` at most one a minute, for a day: what the device page charts.
    /// Unlike `history`, nothing resets it.
    log: VecDeque<(f64, u8)>,
}

/// A level going up with no drop.
#[derive(Debug, Clone, Copy)]
struct Climb {
    /// The level it started from.
    from: f64,
    rises: u32,
    last_rise: f64,
    /// Seconds between the last two rises, once there are two.
    pace: Option<f64>,
}

impl DeviceState {
    fn record(&mut self, now: f64, level: f64) {
        self.follow_climb(now, level);
        if self
            .history
            .back()
            .is_some_and(|&(_, last)| level - last > CHARGE_JUMP)
        {
            self.history.clear();
        }
        if self.history.len() == HISTORY_CAP {
            self.history.pop_front();
        }
        self.history.push_back((now, level));
    }

    fn follow_climb(&mut self, now: f64, level: f64) {
        if let Some((then, last)) = self.last_level {
            if now - then > CHARGE_HOLD_MAX_SECS {
                // How it got here, so long after, says nothing about now.
                self.climb = None;
            }
            if level > last {
                match &mut self.climb {
                    Some(climb) => {
                        climb.pace = Some(now - climb.last_rise);
                        climb.rises += 1;
                        climb.last_rise = now;
                    }
                    None => {
                        self.climb = Some(Climb {
                            from: last,
                            rises: 1,
                            last_rise: now,
                            pace: None,
                        });
                    }
                }
            } else if level < last {
                self.climb = None;
            }
        }
        self.last_level = Some((now, level));
    }

    fn log_level(&mut self, now: f64, level: u8) {
        if self
            .log
            .back()
            .is_none_or(|&(then, _)| now - then >= LOG_STEP_SECS)
        {
            self.log.push_back((now, level));
        }
        while self
            .log
            .front()
            .is_some_and(|&(then, _)| now - then > LOG_SPAN_SECS)
        {
            self.log.pop_front();
        }
    }

    /// No level to follow: a word stands for a range, not a measurement.
    fn forget_levels(&mut self) {
        self.history.clear();
        self.last_level = None;
        self.climb = None;
    }

    /// Whether the level climbs like a charging battery's: [`CHARGE_RISES`] rises with
    /// no drop, more than [`CHARGE_JUMP`] in all, the last one recent (see
    /// [`CHARGE_HOLD_MIN_SECS`] and [`CHARGE_HOLD_MAX_SECS`]).
    fn climbing(&self, now: f64) -> bool {
        let (Some(climb), Some((_, level))) = (self.climb, self.last_level) else {
            return false;
        };
        let hold = climb.pace.map_or(CHARGE_HOLD_MIN_SECS, |pace| {
            (1.5 * pace).clamp(CHARGE_HOLD_MIN_SECS, CHARGE_HOLD_MAX_SECS)
        });
        climb.rises >= CHARGE_RISES
            && level - climb.from > CHARGE_JUMP
            && now - climb.last_rise <= hold
    }

    fn rearm(&mut self, battery: u8, th: Thresholds) {
        if self.alerted == Level::Critical && battery > th.critical.saturating_add(HYSTERESIS) {
            self.alerted = Level::Low;
        }
        if self.alerted == Level::Low && battery > th.low.saturating_add(HYSTERESIS) {
            self.alerted = Level::Ok;
        }
    }
}

/// Per-device alert state plus the global pause.
pub struct Monitor {
    clock: Box<dyn Clock>,
    devices: HashMap<String, DeviceState>,
    paused_until: Option<f64>,
    /// Devices the user doesn't want warnings for (Settings' `mutedDevices`).
    muted: HashSet<String>,
    /// When the last update ran: a device seen then was there all along.
    last_update: Option<f64>,
}

impl Monitor {
    pub fn new(clock: impl Clock + 'static) -> Self {
        Self {
            clock: Box::new(clock),
            devices: HashMap::new(),
            paused_until: None,
            muted: HashSet::new(),
            last_update: None,
        }
    }

    /// The devices that raise no alerts, by id. Their levels are still followed.
    pub fn set_muted(&mut self, ids: &[String]) {
        self.muted = ids.iter().cloned().collect();
    }

    /// The monitor's current time (scaled in demo mode).
    pub fn now(&self) -> f64 {
        self.clock.now()
    }

    /// Feed the latest device list and get the alerts to raise.
    pub fn update(&mut self, devices: &[Device], th: Thresholds) -> Update {
        let now = self.clock.now();
        if self.paused_until.is_some_and(|until| now >= until) {
            self.paused_until = None;
        }
        let paused = self.paused_until.is_some();
        let previous = self.last_update.replace(now);
        let mut out = Update::default();

        for device in devices {
            let Some(battery) = device.effective_battery() else {
                continue;
            };
            let known = self.devices.contains_key(&device.id);
            let state = self.devices.entry(device.id.clone()).or_default();
            let was_there = known && previous == Some(state.last_seen);
            state.last_seen = now;
            if device.coarse.is_some() {
                // A word stands for a range, not a measurement: no estimate from it.
                state.forget_levels();
            } else {
                state.record(now, f64::from(battery));
                state.log_level(now, battery);
            }

            let before = state.alerted;
            state.rearm(battery, th);
            let charging = match device.charge {
                Some(charge) => charge != Charge::NotCharging,
                None => state.climbing(now),
            };
            let was_charging = std::mem::replace(&mut state.charging, charging);
            let muted = self.muted.contains(&device.id);
            if charging && !was_charging && was_there && !muted && !paused {
                out.charging_started.push(device.id.clone());
            }
            // A charging device is taken care of, and a muted one is the user's call:
            // neither raises alerts, so neither has a card.
            let quiet = charging || muted;
            let was_quiet = std::mem::replace(&mut state.quiet, quiet);
            // A critical card closes when the level recovers, when charging starts, or
            // when the device is muted.
            let may_have_card = before == Level::Critical && !was_quiet;
            if may_have_card && (state.alerted != Level::Critical || quiet) {
                out.resolved.push(device.id.clone());
            }
            if quiet {
                continue;
            }

            match state.snoozed_until {
                Some(until) if now < until => continue,
                Some(_) => state.snoozed_until = None,
                None => {}
            }
            if paused {
                continue;
            }

            let level = th.level(battery);
            if level > state.alerted {
                state.alerted = level;
                out.alerts.push(Alert {
                    device_id: device.id.clone(),
                    device_name: device.name.clone(),
                    level,
                    battery,
                    coarse: device.coarse,
                    minutes_left: estimate_minutes(&state.history, now),
                });
            }
        }

        self.devices
            .retain(|_, state| now - state.last_seen < FORGET_AFTER_SECS);
        out
    }

    /// No alerts for this device for `secs`; afterwards it alerts again at whatever
    /// level it is then at.
    pub fn snooze(&mut self, device_id: &str, secs: f64) {
        let now = self.clock.now();
        let state = self.devices.entry(device_id.to_owned()).or_default();
        state.snoozed_until = Some(now + secs);
        state.alerted = Level::Ok;
        state.last_seen = now;
    }

    /// A global snooze: no alerts for any device for `secs`, then every device alerts
    /// again at its current level.
    pub fn pause_all(&mut self, secs: f64) {
        self.paused_until = Some(self.clock.now() + secs);
        for state in self.devices.values_mut() {
            state.alerted = Level::Ok;
        }
    }

    /// End a [`pause_all`](Self::pause_all) early.
    pub fn resume_all(&mut self) {
        self.paused_until = None;
    }

    /// Monitor time when the global pause ends, if alerts are paused.
    pub fn paused_until(&self) -> Option<f64> {
        self.paused_until.filter(|&until| self.clock.now() < until)
    }

    /// Estimated minutes until the device switches off; none while it charges.
    pub fn minutes_left(&self, device_id: &str) -> Option<f64> {
        let state = self
            .devices
            .get(device_id)
            .filter(|state| !state.charging)?;
        estimate_minutes(&state.history, self.clock.now())
    }

    /// The device's levels over the last day, oldest first, as `(seconds ago, level)`:
    /// one a minute at most, and the latest reading last.
    pub fn history(&self, device_id: &str) -> Vec<(f64, u8)> {
        let Some(state) = self.devices.get(device_id) else {
            return Vec::new();
        };
        let now = self.clock.now();
        let mut points: Vec<(f64, u8)> = state
            .log
            .iter()
            .map(|&(then, level)| (now - then, level))
            .filter(|&(ago, _)| ago <= LOG_SPAN_SECS)
            .collect();
        // The log keeps one level a minute: the latest reading may be newer, or have
        // come at the same moment as the last one logged.
        if let Some((then, level)) = state.last_level {
            let (ago, level) = (now - then, level.round().clamp(0.0, 100.0) as u8);
            match points.last_mut() {
                Some(last) if last.0 > ago => points.push((ago, level)),
                Some(last) if last.0 >= ago => last.1 = level,
                _ => {}
            }
        }
        points
    }

    /// How long until a snoozed device may alert again, in seconds.
    pub fn snoozed_for(&self, device_id: &str) -> Option<f64> {
        let now = self.clock.now();
        self.devices
            .get(device_id)?
            .snoozed_until
            .map(|until| until - now)
            .filter(|&left| left > 0.0)
    }

    /// Whether the device's level climbs like a charging battery's: what the view shows
    /// for a device that doesn't say whether it charges.
    pub fn inferred_charging(&self, device_id: &str) -> bool {
        self.devices
            .get(device_id)
            .is_some_and(|state| state.climbing(self.clock.now()))
    }
}

/// Least-squares fit over the samples of the last hour. Needs at least 3 samples
/// spanning at least 120 s and a draining slope; `None` otherwise.
fn estimate_minutes(history: &VecDeque<(f64, f64)>, now: f64) -> Option<f64> {
    let first_recent = history
        .iter()
        .position(|&(t, _)| now - t <= ESTIMATE_WINDOW_SECS)?;
    let recent = history.range(first_recent..);
    let n = recent.len();
    if n < ESTIMATE_MIN_SAMPLES {
        return None;
    }
    let (t0, _) = history[first_recent];
    let &(t_last, last_level) = history.back()?;
    if t_last - t0 < ESTIMATE_MIN_SPAN_SECS {
        return None;
    }

    // Times are shifted by t0 so large Unix timestamps don't eat f64 precision.
    let count = n as f64;
    let (sum_t, sum_l) = recent
        .clone()
        .fold((0.0, 0.0), |(st, sl), &(t, l)| (st + (t - t0), sl + l));
    let (mean_t, mean_l) = (sum_t / count, sum_l / count);
    let (cov, var) = recent.fold((0.0, 0.0), |(c, v), &(t, l)| {
        let dt = t - t0 - mean_t;
        (c + dt * (l - mean_l), v + dt * dt)
    });
    let slope = cov / var; // percent per second

    // NaN (all samples at one instant) fails the comparison too.
    if slope.is_nan() || slope >= FLAT_SLOPE {
        return None;
    }
    Some((last_level / -slope / 60.0).max(0.0))
}

/// "less than a minute", "about N min" or "about X.Y h".
pub fn format_time_left(minutes: f64) -> String {
    if minutes < 1.0 {
        "less than a minute".to_owned()
    } else if minutes < 90.0 {
        format!("about {} min", minutes.round() as u32)
    } else {
        format!("about {:.1} h", minutes / 60.0)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::model::Coarse;

    const TH: Thresholds = Thresholds {
        low: 20,
        critical: 10,
    };
    const T0: f64 = 1_800_000_000.0; // a realistic Unix timestamp

    /// A monitor with a hand-driven clock.
    struct Harness {
        time: Arc<Mutex<f64>>,
        monitor: Monitor,
    }

    impl Harness {
        fn new() -> Self {
            let time = Arc::new(Mutex::new(T0));
            let clock_time = Arc::clone(&time);
            let monitor = Monitor::new(move || *clock_time.lock().unwrap());
            Self { time, monitor }
        }

        fn advance(&self, secs: f64) {
            *self.time.lock().unwrap() += secs;
        }

        /// Report one device at `battery` and return the alerted levels.
        fn feed(&mut self, battery: u8) -> Vec<Level> {
            self.feed_device(&mouse(battery))
                .alerts
                .iter()
                .map(|a| a.level)
                .collect()
        }

        fn feed_device(&mut self, device: &Device) -> Update {
            self.monitor.update(std::slice::from_ref(device), TH)
        }
    }

    fn mouse(battery: u8) -> Device {
        Device::new("AA:BB:CC:DD:EE:01", "MX Master", Some(battery), "test")
    }

    fn history(samples: &[(f64, f64)]) -> VecDeque<(f64, f64)> {
        samples.iter().map(|&(t, l)| (T0 + t, l)).collect()
    }

    // ---- escalation and repeats ----

    #[test]
    fn ok_level_raises_nothing() {
        let mut h = Harness::new();
        assert!(h.feed(80).is_empty());
        assert!(h.feed(21).is_empty());
    }

    #[test]
    fn escalates_low_then_critical_once_each() {
        let mut h = Harness::new();
        assert!(h.feed(50).is_empty());
        assert_eq!(h.feed(20), [Level::Low]);
        assert!(h.feed(18).is_empty());
        assert!(h.feed(15).is_empty());
        assert_eq!(h.feed(10), [Level::Critical]);
        assert!(h.feed(8).is_empty());
        assert!(h.feed(2).is_empty());
    }

    #[test]
    fn first_seen_at_critical_alerts_only_critical() {
        let mut h = Harness::new();
        assert_eq!(h.feed(7), [Level::Critical]);
        assert!(h.feed(7).is_empty());
    }

    #[test]
    fn alert_carries_device_details() {
        let mut h = Harness::new();
        let update = h.feed_device(&mouse(18));
        assert_eq!(
            update.alerts,
            [Alert {
                device_id: "AA:BB:CC:DD:EE:01".into(),
                device_name: "MX Master".into(),
                level: Level::Low,
                battery: 18,
                coarse: None,
                minutes_left: None,
            }]
        );
    }

    #[test]
    fn coarse_levels_alert_without_an_estimate() {
        use crate::model::Coarse;
        let mut h = Harness::new();
        let keyboard = |coarse: Coarse| {
            Device::new("kb", "MX Keys", None, "test")
                .coarse(coarse)
                .resolve_coarse(TH)
        };
        for _ in 0..5 {
            assert!(h.feed_device(&keyboard(Coarse::Normal)).alerts.is_empty());
            h.advance(600.0);
        }
        let update = h.feed_device(&keyboard(Coarse::Low));
        assert_eq!(update.alerts.len(), 1);
        assert_eq!(update.alerts[0].level, Level::Low);
        assert_eq!(update.alerts[0].coarse, Some(Coarse::Low));
        h.advance(600.0);
        let update = h.feed_device(&keyboard(Coarse::Critical));
        assert_eq!(update.alerts[0].level, Level::Critical);
        assert_eq!(update.alerts[0].minutes_left, None);
        assert_eq!(h.monitor.minutes_left("kb"), None);
    }

    #[test]
    fn devices_are_tracked_independently() {
        let mut h = Harness::new();
        let kb = Device::new("kb", "Keyboard", Some(15), "test");
        let update = h.monitor.update(&[mouse(9), kb.clone()], TH);
        let got: Vec<_> = update
            .alerts
            .iter()
            .map(|a| (a.device_id.as_str(), a.level))
            .collect();
        assert_eq!(
            got,
            [("AA:BB:CC:DD:EE:01", Level::Critical), ("kb", Level::Low)]
        );
        assert!(h.monitor.update(&[mouse(9), kb], TH).alerts.is_empty());
    }

    #[test]
    fn unknown_battery_gets_no_alerts() {
        let mut h = Harness::new();
        let speaker = Device::new("sp", "Speaker", None, "test");
        assert!(h.feed_device(&speaker).alerts.is_empty());
        let only_case = Device::new("ep", "Earbuds", None, "test").with_component("Case", 2);
        assert!(h.feed_device(&only_case).alerts.is_empty());
    }

    #[test]
    fn earbuds_alert_on_weakest_bud_not_the_case() {
        let mut h = Harness::new();
        let buds = Device::new("ep", "Earbuds", None, "test")
            .with_component("Left", 26)
            .with_component("Right", 19)
            .with_component("Case", 4);
        let update = h.feed_device(&buds);
        assert_eq!(update.alerts.len(), 1);
        assert_eq!(update.alerts[0].level, Level::Low);
        assert_eq!(update.alerts[0].battery, 19);
    }

    // ---- hysteresis re-arm ----

    #[test]
    fn low_rearms_only_above_low_plus_margin() {
        let mut h = Harness::new();
        assert_eq!(h.feed(18), [Level::Low]);
        assert!(h.feed(25).is_empty()); // 25 = low + 5: not re-armed
        assert!(h.feed(19).is_empty());
        assert!(h.feed(26).is_empty()); // > low + 5: re-armed to Ok
        assert_eq!(h.feed(20), [Level::Low]);
    }

    #[test]
    fn critical_rearms_to_low_above_critical_plus_margin() {
        let mut h = Harness::new();
        assert_eq!(h.feed(8), [Level::Critical]);

        let update = h.feed_device(&mouse(15)); // = critical + 5: still critical
        assert!(update.alerts.is_empty() && update.resolved.is_empty());

        let update = h.feed_device(&mouse(16)); // re-armed to Low, card resolves
        assert!(update.alerts.is_empty());
        assert_eq!(update.resolved, ["AA:BB:CC:DD:EE:01"]);

        assert!(h.feed(18).is_empty()); // Low already alerted
        assert_eq!(h.feed(10), [Level::Critical]);
    }

    #[test]
    fn charging_from_critical_to_full_rearms_both_levels() {
        let mut h = Harness::new();
        assert_eq!(h.feed(5), [Level::Critical]);
        let update = h.feed_device(&mouse(90));
        assert_eq!(update.resolved, ["AA:BB:CC:DD:EE:01"]);
        assert_eq!(h.feed(20), [Level::Low]);
        assert_eq!(h.feed(10), [Level::Critical]);
    }

    #[test]
    fn rearm_does_not_overflow_with_high_thresholds() {
        let mut h = Harness::new();
        let th = Thresholds {
            low: 253,
            critical: 252,
        };
        assert_eq!(h.monitor.update(&[mouse(100)], th).alerts.len(), 1);
        assert!(h.monitor.update(&[mouse(100)], th).alerts.is_empty());
    }

    // ---- snooze and pause ----

    #[test]
    fn snooze_silences_then_realerts_at_current_level() {
        let mut h = Harness::new();
        assert_eq!(h.feed(8), [Level::Critical]);
        h.monitor.snooze("AA:BB:CC:DD:EE:01", 1800.0);

        h.advance(60.0);
        assert!(h.feed(7).is_empty());
        h.advance(1700.0);
        assert!(h.feed(6).is_empty());

        h.advance(41.0); // 1801 s after snoozing
        assert_eq!(h.feed(5), [Level::Critical]);
        assert!(h.feed(5).is_empty());
    }

    #[test]
    fn snooze_ending_at_low_level_alerts_low() {
        let mut h = Harness::new();
        assert_eq!(h.feed(9), [Level::Critical]);
        h.monitor.snooze("AA:BB:CC:DD:EE:01", 1800.0);
        h.advance(900.0);
        assert!(h.feed(17).is_empty()); // charged a bit while snoozed
        h.advance(901.0);
        assert_eq!(h.feed(17), [Level::Low]);
    }

    #[test]
    fn snooze_of_one_device_leaves_others_alone() {
        let mut h = Harness::new();
        h.monitor.snooze("AA:BB:CC:DD:EE:01", 1800.0);
        let kb = Device::new("kb", "Keyboard", Some(9), "test");
        let update = h.monitor.update(&[mouse(9), kb], TH);
        assert_eq!(update.alerts.len(), 1);
        assert_eq!(update.alerts[0].device_id, "kb");
    }

    #[test]
    fn pause_all_silences_every_device_until_it_ends() {
        let mut h = Harness::new();
        assert_eq!(h.feed(18), [Level::Low]);
        h.monitor.pause_all(3600.0);
        assert!(h.monitor.paused_until().is_some());

        let kb = Device::new("kb", "Keyboard", Some(5), "test");
        h.advance(60.0);
        assert!(
            h.monitor
                .update(&[mouse(15), kb.clone()], TH)
                .alerts
                .is_empty()
        );

        h.advance(3541.0);
        assert!(h.monitor.paused_until().is_none());
        let levels: Vec<_> = h
            .monitor
            .update(&[mouse(15), kb], TH)
            .alerts
            .iter()
            .map(|a| a.level)
            .collect();
        assert_eq!(levels, [Level::Low, Level::Critical]);
    }

    #[test]
    fn resume_all_ends_the_pause_early() {
        let mut h = Harness::new();
        assert_eq!(h.feed(18), [Level::Low]);
        h.monitor.pause_all(3600.0);
        assert!(h.feed(18).is_empty());
        h.monitor.resume_all();
        assert!(h.monitor.paused_until().is_none());
        assert_eq!(h.feed(18), [Level::Low]);
    }

    // ---- bookkeeping ----

    #[test]
    fn forgets_devices_not_seen_for_a_day() {
        let mut h = Harness::new();
        assert_eq!(h.feed(18), [Level::Low]);
        h.advance(FORGET_AFTER_SECS + 1.0);
        h.monitor.update(&[], TH);
        assert_eq!(h.feed(18), [Level::Low]); // fresh state
    }

    #[test]
    fn remembers_devices_that_briefly_disconnect() {
        let mut h = Harness::new();
        assert_eq!(h.feed(18), [Level::Low]);
        h.advance(600.0);
        h.monitor.update(&[], TH);
        assert!(h.feed(18).is_empty());
    }

    #[test]
    fn history_is_capped() {
        let mut h = Harness::new();
        for _ in 0..(HISTORY_CAP + 50) {
            h.feed(50);
            h.advance(1.0);
        }
        assert_eq!(
            h.monitor.devices["AA:BB:CC:DD:EE:01"].history.len(),
            HISTORY_CAP
        );
    }

    // ---- estimator ----

    #[test]
    fn estimates_a_steady_drain() {
        // 1 % per minute, last level 48 % -> 48 minutes.
        let h = history(&[(0.0, 50.0), (60.0, 49.0), (120.0, 48.0)]);
        let minutes = estimate_minutes(&h, T0 + 120.0).unwrap();
        assert!((minutes - 48.0).abs() < 1e-6, "{minutes}");
    }

    #[test]
    fn estimate_fits_noisy_samples() {
        // Integer readings with a stall: the fitted slope is 2160/252000 %/s,
        // so 30 % lasts 30 / (2160/252000) / 60 = 58.33 min.
        let h = history(&[
            (0.0, 35.0),
            (120.0, 34.0),
            (240.0, 34.0),
            (360.0, 32.0),
            (480.0, 31.0),
            (600.0, 30.0),
        ]);
        let minutes = estimate_minutes(&h, T0 + 600.0).unwrap();
        assert!((minutes - 58.333).abs() < 0.01, "{minutes}");
    }

    #[test]
    fn no_estimate_with_too_few_samples() {
        let h = history(&[(0.0, 50.0), (300.0, 45.0)]);
        assert_eq!(estimate_minutes(&h, T0 + 300.0), None);
    }

    #[test]
    fn no_estimate_when_span_is_too_short() {
        let h = history(&[(0.0, 50.0), (30.0, 49.0), (60.0, 48.0), (119.0, 47.0)]);
        assert_eq!(estimate_minutes(&h, T0 + 119.0), None);
    }

    #[test]
    fn no_estimate_when_flat() {
        let h = history(&[(0.0, 50.0), (60.0, 50.0), (120.0, 50.0), (180.0, 50.0)]);
        assert_eq!(estimate_minutes(&h, T0 + 180.0), None);
    }

    #[test]
    fn no_estimate_when_rising() {
        let h = history(&[(0.0, 50.0), (60.0, 51.0), (120.0, 52.0)]);
        assert_eq!(estimate_minutes(&h, T0 + 120.0), None);
    }

    #[test]
    fn estimate_ignores_samples_older_than_an_hour() {
        // A steep old drain, then an hour-plus of flat readings: no estimate.
        let mut samples = vec![(0.0, 90.0), (60.0, 80.0), (120.0, 70.0)];
        samples.extend((0..5).map(|i| (3700.0 + 60.0 * f64::from(i), 70.0)));
        let h = history(&samples);
        assert_eq!(estimate_minutes(&h, T0 + 3940.0), None);
    }

    #[test]
    fn estimate_is_clamped_at_zero() {
        let h = history(&[(0.0, 2.0), (60.0, 1.0), (120.0, 0.0)]);
        assert_eq!(estimate_minutes(&h, T0 + 120.0), Some(0.0));
    }

    #[test]
    fn charging_jump_clears_history() {
        let mut h = Harness::new();
        for (i, level) in [50, 49, 48, 47].into_iter().enumerate() {
            if i > 0 {
                h.advance(60.0);
            }
            h.feed(level);
        }
        assert!(h.monitor.minutes_left("AA:BB:CC:DD:EE:01").is_some());

        h.advance(60.0);
        h.feed(53); // +6 %: charging
        assert_eq!(h.monitor.devices["AA:BB:CC:DD:EE:01"].history.len(), 1);
        assert_eq!(h.monitor.minutes_left("AA:BB:CC:DD:EE:01"), None);
    }

    // ---- charging ----

    const ID: &str = "AA:BB:CC:DD:EE:01";

    /// Feeds the levels two minutes apart.
    fn feed_every_2_min(h: &mut Harness, levels: &[u8]) {
        for &level in levels {
            h.advance(120.0);
            h.feed(level);
        }
    }

    #[test]
    fn a_level_that_keeps_rising_counts_as_charging() {
        let mut h = Harness::new();
        h.feed(40);
        feed_every_2_min(&mut h, &[41, 42]);
        // Two rises, but only 2 % in all.
        assert!(!h.monitor.inferred_charging(ID));
        feed_every_2_min(&mut h, &[43]);
        assert!(h.monitor.inferred_charging(ID));
        // Flat for a while: still charging while the last rise is at most 10 min old.
        feed_every_2_min(&mut h, &[43, 43, 43, 43, 43]);
        assert!(h.monitor.inferred_charging(ID));
        feed_every_2_min(&mut h, &[43]);
        assert!(!h.monitor.inferred_charging(ID));
    }

    #[test]
    fn a_drop_ends_the_climb() {
        let mut h = Harness::new();
        h.feed(40);
        feed_every_2_min(&mut h, &[42, 44]);
        assert!(h.monitor.inferred_charging(ID));
        feed_every_2_min(&mut h, &[43]);
        assert!(!h.monitor.inferred_charging(ID));
        // A new climb starts from the drop.
        feed_every_2_min(&mut h, &[44, 45]);
        assert!(!h.monitor.inferred_charging(ID));
        feed_every_2_min(&mut h, &[46]);
        assert!(h.monitor.inferred_charging(ID));
    }

    #[test]
    fn one_jump_alone_is_not_charging() {
        let mut h = Harness::new();
        h.feed(40);
        feed_every_2_min(&mut h, &[50]);
        assert!(!h.monitor.inferred_charging(ID));
        feed_every_2_min(&mut h, &[51]);
        assert!(h.monitor.inferred_charging(ID));
    }

    #[test]
    fn a_level_given_as_a_word_never_counts_as_charging() {
        let mut h = Harness::new();
        h.feed(40);
        feed_every_2_min(&mut h, &[42, 44]);
        assert!(h.monitor.inferred_charging(ID));
        h.feed_device(&mouse(100).coarse(Coarse::Full));
        assert!(!h.monitor.inferred_charging(ID));
    }

    #[test]
    fn no_alerts_while_a_device_says_it_charges() {
        let mut h = Harness::new();
        let update = h.feed_device(&mouse(8).charge(Charge::Charging));
        assert!(update.alerts.is_empty());
        assert!(
            h.feed_device(&mouse(9).charge(Charge::Full))
                .alerts
                .is_empty()
        );
        // Off the charger, still critical: now it alerts.
        let update = h.feed_device(&mouse(9).charge(Charge::NotCharging));
        let levels: Vec<Level> = update.alerts.iter().map(|a| a.level).collect();
        assert_eq!(levels, [Level::Critical]);
    }

    #[test]
    fn the_critical_card_closes_when_charging_starts() {
        let mut h = Harness::new();
        assert_eq!(h.feed(8), [Level::Critical]);
        let update = h.feed_device(&mouse(8).charge(Charge::Charging));
        assert_eq!(update.resolved, [ID]);
        // Only when it starts.
        assert!(
            h.feed_device(&mouse(9).charge(Charge::Charging))
                .resolved
                .is_empty()
        );
    }

    #[test]
    fn an_inferred_charge_also_closes_the_card_and_hides_the_estimate() {
        let mut h = Harness::new();
        assert_eq!(h.feed(9), [Level::Critical]);
        h.advance(120.0);
        assert!(h.feed_device(&mouse(10)).resolved.is_empty());
        h.advance(120.0);
        // Two rises, 3 % in all: charging. 12 % isn't past the re-arm margin yet.
        assert_eq!(h.feed_device(&mouse(12)).resolved, [ID]);
        assert_eq!(h.monitor.minutes_left(ID), None);
        // Past it, the card is already closed.
        h.advance(120.0);
        assert!(h.feed_device(&mouse(20)).resolved.is_empty());
    }

    #[test]
    fn a_level_that_rises_in_big_steps_holds_its_charge_between_them() {
        let mut h = Harness::new();
        let every_15_min = |h: &mut Harness, level| {
            h.advance(900.0);
            h.feed(level);
        };
        h.feed(30);
        every_15_min(&mut h, 40);
        every_15_min(&mut h, 50);
        assert!(h.monitor.inferred_charging(ID));
        // 15 min between rises: it holds for 22.5 min.
        every_15_min(&mut h, 50);
        assert!(h.monitor.inferred_charging(ID));
        every_15_min(&mut h, 50);
        assert!(!h.monitor.inferred_charging(ID));

        // Never longer than 30 min.
        let mut h = Harness::new();
        h.feed(30);
        for level in [40, 50] {
            h.advance(1500.0);
            h.feed(level);
        }
        h.advance(1800.0);
        assert!(h.monitor.inferred_charging(ID));
        h.advance(1.0);
        assert!(!h.monitor.inferred_charging(ID));
    }

    #[test]
    fn a_rise_after_a_long_gap_starts_a_new_climb() {
        let mut h = Harness::new();
        h.feed(40);
        feed_every_2_min(&mut h, &[41]);
        // Away for two hours, back higher: one rise, not yet charging.
        h.advance(7200.0);
        h.feed(45);
        assert!(!h.monitor.inferred_charging(ID));
        feed_every_2_min(&mut h, &[46]);
        assert!(h.monitor.inferred_charging(ID));
    }

    #[test]
    fn what_the_device_says_wins_over_a_climbing_level() {
        let mut h = Harness::new();
        assert_eq!(h.feed(5), [Level::Critical]);
        for level in [6, 8, 10] {
            h.advance(120.0);
            let update = h.feed_device(&mouse(level).charge(Charge::NotCharging));
            assert!(update.resolved.is_empty(), "{level}");
        }
        // The guess is there for the view, which lets the device's word win.
        assert!(h.monitor.inferred_charging(ID));
    }

    #[test]
    fn no_estimate_while_a_device_says_it_charges() {
        let mut h = Harness::new();
        for level in [50, 49, 48, 47] {
            h.feed(level);
            h.advance(60.0);
        }
        assert!(h.monitor.minutes_left(ID).is_some());
        h.feed_device(&mouse(47).charge(Charge::Charging));
        assert_eq!(h.monitor.minutes_left(ID), None);
        h.advance(60.0);
        h.feed_device(&mouse(46).charge(Charge::NotCharging));
        assert!(h.monitor.minutes_left(ID).is_some());
    }

    // ---- the pill: charging that starts ----

    #[test]
    fn charging_that_starts_is_reported_once() {
        let mut h = Harness::new();
        assert!(h.feed_device(&mouse(40)).charging_started.is_empty());
        h.advance(60.0);
        let plugged = mouse(40).charge(Charge::Charging);
        assert_eq!(h.feed_device(&plugged).charging_started, [ID]);
        h.advance(60.0);
        assert!(h.feed_device(&plugged).charging_started.is_empty());
        h.advance(60.0);
        h.feed_device(&mouse(41).charge(Charge::NotCharging));
        h.advance(60.0);
        assert_eq!(h.feed_device(&plugged).charging_started, [ID]);
    }

    #[test]
    fn charging_guessed_from_a_rising_level_is_reported_too() {
        let mut h = Harness::new();
        let mut started = Vec::new();
        for level in [30, 33, 36, 39] {
            started.extend(h.feed_device(&mouse(level)).charging_started);
            h.advance(120.0);
        }
        assert_eq!(started, [ID]);
    }

    #[test]
    fn a_device_connected_already_charging_is_no_news() {
        let mut h = Harness::new();
        let plugged = mouse(40).charge(Charge::Charging);
        assert!(h.feed_device(&plugged).charging_started.is_empty());

        // Gone for a reading, then back charging: it was connected, not plugged in.
        h.advance(60.0);
        h.feed_device(&mouse(40).charge(Charge::NotCharging));
        h.advance(60.0);
        h.monitor.update(&[], TH);
        h.advance(60.0);
        assert!(h.feed_device(&plugged).charging_started.is_empty());
    }

    #[test]
    fn charging_while_paused_or_muted_is_not_reported() {
        let mut h = Harness::new();
        h.feed_device(&mouse(40));
        h.monitor.pause_all(3600.0);
        h.advance(60.0);
        assert!(
            h.feed_device(&mouse(40).charge(Charge::Charging))
                .charging_started
                .is_empty()
        );

        let mut h = Harness::new();
        h.feed_device(&mouse(40));
        h.monitor.set_muted(&[ID.to_owned()]);
        h.advance(60.0);
        assert!(
            h.feed_device(&mouse(40).charge(Charge::Charging))
                .charging_started
                .is_empty()
        );
    }

    // ---- the device page: its log, mutes and snoozes ----

    #[test]
    fn the_log_keeps_one_level_a_minute_and_the_latest_reading() {
        let mut h = Harness::new();
        for level in [50, 50, 49, 49, 48] {
            h.feed(level);
            h.advance(30.0);
        }
        // Readings at 0, 30, 60, 90 and 120 s; logged at 0, 60 and 120 s. It is now
        // 150 s.
        assert_eq!(h.monitor.history(ID), [(150.0, 50), (90.0, 49), (30.0, 48)]);
        h.feed(47);
        // The reading at 150 s is too soon for the log, but the latest.
        assert_eq!(
            h.monitor.history(ID),
            [(150.0, 50), (90.0, 49), (30.0, 48), (0.0, 47)]
        );
        assert!(h.monitor.history("unknown").is_empty());
    }

    #[test]
    fn the_log_covers_a_day_and_skips_words() {
        let mut h = Harness::new();
        for i in 0..30 {
            h.feed(100 - i);
            h.advance(3600.0);
        }
        // A reading every hour for 30 h, the last an hour ago: the last 24 h are
        // left (the one exactly a day old included).
        let history = h.monitor.history(ID);
        assert_eq!(history.len(), 24);
        assert_eq!(history[0], (24.0 * 3600.0, 94));
        assert_eq!(history[23], (3600.0, 71));
        // A level given as a word isn't logged.
        h.feed_device(&mouse(60).coarse(Coarse::Normal));
        assert_eq!(h.monitor.history(ID), history);
    }

    #[test]
    fn a_muted_device_never_alerts_and_its_card_closes() {
        let mut h = Harness::new();
        assert_eq!(h.feed(8), [Level::Critical]);
        h.monitor.set_muted(&[ID.to_owned()]);
        let update = h.feed_device(&mouse(7));
        assert_eq!(update.resolved, [ID]);
        assert!(update.alerts.is_empty());
        assert!(h.feed_device(&mouse(5)).resolved.is_empty());
        // Its levels are still followed.
        assert_eq!(h.monitor.history(ID).last(), Some(&(0.0, 5)));

        // Unmuted while still critical: it already warned at this level.
        h.monitor.set_muted(&[]);
        assert!(h.feed(4).is_empty());
    }

    #[test]
    fn a_device_muted_before_its_warning_warns_once_unmuted() {
        let mut h = Harness::new();
        h.monitor.set_muted(&[ID.to_owned()]);
        assert!(h.feed(18).is_empty());
        assert!(h.feed(9).is_empty());
        h.monitor.set_muted(&[]);
        assert_eq!(h.feed(9), [Level::Critical]);
    }

    #[test]
    fn a_snooze_says_how_long_it_has_left() {
        let mut h = Harness::new();
        h.feed(8);
        assert_eq!(h.monitor.snoozed_for(ID), None);
        h.monitor.snooze(ID, 1800.0);
        h.advance(600.0);
        assert_eq!(h.monitor.snoozed_for(ID), Some(1200.0));
        h.advance(1200.0);
        assert_eq!(h.monitor.snoozed_for(ID), None);
    }

    #[test]
    fn small_rise_is_noise_and_keeps_history() {
        let mut h = Harness::new();
        h.feed(50);
        h.advance(60.0);
        h.feed(52); // +2 %: not more than the charge jump
        assert_eq!(h.monitor.devices["AA:BB:CC:DD:EE:01"].history.len(), 2);
    }

    #[test]
    fn critical_alert_includes_estimate_once_available() {
        let mut h = Harness::new();
        for level in [14, 13, 12, 11] {
            assert!(h.feed(level).iter().all(|&l| l == Level::Low));
            h.advance(60.0);
        }
        let update = h.feed_device(&mouse(10));
        let minutes = update.alerts[0].minutes_left.unwrap();
        assert!((minutes - 10.0).abs() < 1e-6, "{minutes}");
    }

    #[test]
    fn minutes_left_for_unknown_device_is_none() {
        let h = Harness::new();
        assert_eq!(h.monitor.minutes_left("nope"), None);
    }

    // ---- formatting ----

    #[test]
    fn formats_time_left() {
        assert_eq!(format_time_left(0.0), "less than a minute");
        assert_eq!(format_time_left(0.99), "less than a minute");
        assert_eq!(format_time_left(1.0), "about 1 min");
        assert_eq!(format_time_left(12.4), "about 12 min");
        assert_eq!(format_time_left(25.0), "about 25 min");
        assert_eq!(format_time_left(89.4), "about 89 min");
        assert_eq!(format_time_left(90.0), "about 1.5 h");
        assert_eq!(format_time_left(150.0), "about 2.5 h");
        assert_eq!(format_time_left(605.0), "about 10.1 h");
    }

    // ---- clocks ----

    #[test]
    fn scaled_clock_runs_faster_than_wall_time() {
        let clock = ScaledClock {
            start: unix_now() - 10.0,
            factor: 60.0,
        };
        let elapsed = clock.now() - clock.start;
        assert!((600.0..700.0).contains(&elapsed), "{elapsed}");
    }
}
