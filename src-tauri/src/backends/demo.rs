//! Fake devices that drain quickly, for developing the UI without hardware
//! (`--demo`). Levels are a pure function of elapsed time, so extra reads
//! (e.g. *Refresh now*) don't speed up the drain.
//!
//! The list has every kind of row (PLAN §4.4): Bluetooth devices with and without a
//! level, USB devices, and a receiver with two devices behind it, one of which
//! reports its level only as a word. The webcam drops out for one tick every
//! [`WEBCAM_EVERY`] ticks, so the list's add/remove path gets used.
//!
//! Two of them charge: the headphones without saying so, so the monitor infers it
//! from their rising level ([`HEADPHONES`]), and the travel mouse saying when it
//! charges and when it's full ([`TRAVEL_MOUSE`]).

use super::{Backend, ReadRequest, SourceRead};
use crate::model::{Charge, Coarse, Device, Kind};
use crate::monitor::{Clock, SystemClock};

/// One drain step every this many seconds.
pub const TICK_SECS: f64 = 3.0;
/// The webcam is missing for one tick in every this many (2 min).
pub const WEBCAM_EVERY: u64 = 40;
/// The coarse keyboard moves to the next word every this many ticks (30 s).
const COARSE_STEP_TICKS: u64 = 10;

const SOURCE: &str = "demo";

const WEBCAM: &str = "usb:DE00:0002@1-2";
const RECEIVER: &str = "usb:DE00:0003@1-3";

/// `(start level, drain per tick)`.
type Drain = (f64, f64);

/// The headphones: plugged in when empty, they charge back to 100 without saying so.
const HEADPHONES: Cycle = Cycle {
    floor: 0.0,
    charge: 4.0,
    full_ticks: 0.0,
    drain: 1.5,
};
/// The travel mouse starts on its charger, says it's charging, then full for 30 s,
/// drains down to 5 % (its alerts on the way), and charges again.
const TRAVEL_MOUSE: Cycle = Cycle {
    floor: 5.0,
    charge: 3.0,
    full_ticks: 10.0,
    drain: 0.5,
};

pub struct DemoBackend {
    clock: Box<dyn Clock>,
    start: f64,
}

impl DemoBackend {
    pub fn new() -> Self {
        Self::with_clock(SystemClock)
    }

    pub fn with_clock(clock: impl Clock + 'static) -> Self {
        let start = clock.now();
        Self {
            clock: Box::new(clock),
            start,
        }
    }

    fn devices_at(&self, ticks: u64) -> Vec<Device> {
        let level = |drain: Drain| level_at(drain, ticks as f64);
        let (headphones, _) = HEADPHONES.at(HEADPHONES.offset(34.0, false), ticks as f64);
        let (travel_mouse, travel_charge) =
            TRAVEL_MOUSE.at(TRAVEL_MOUSE.offset(46.0, true), ticks as f64);
        let mut devices = vec![
            // The first four keep the ids and starting levels the alert checks rely on.
            Device::new("00:DE:00:00:00:01", "Headphones", Some(headphones), SOURCE)
                .kind(Kind::Headphones),
            Device::new(
                "00:DE:00:00:00:02",
                "Mouse",
                Some(level((18.0, 1.0))),
                SOURCE,
            )
            .kind(Kind::Mouse),
            Device::new(
                "00:DE:00:00:00:03",
                "Keyboard",
                Some(level((72.0, 0.3))),
                SOURCE,
            )
            .kind(Kind::Keyboard),
            Device::new("00:DE:00:00:00:04", "Earbuds", None, SOURCE)
                .kind(Kind::Earbuds)
                .with_component("Left", level((26.0, 0.8)))
                .with_component("Right", level((22.0, 1.0)))
                .with_component("Case", level((60.0, 0.25))),
            Device::new("00:DE:00:00:00:05", "Bluetooth Speaker", None, SOURCE).kind(Kind::Speaker),
            Device::new("usb:DE00:0001@1-1", "USB Keyboard", None, SOURCE)
                .usb()
                .kind(Kind::Keyboard),
            Device::new(WEBCAM, "HD Webcam", None, SOURCE)
                .usb()
                .kinds([Kind::Webcam, Kind::Microphone]),
            Device::new(RECEIVER, "USB Receiver", None, SOURCE)
                .usb()
                .receiver()
                .kinds([Kind::Mouse, Kind::Keyboard]),
            Device::new(
                "usb:DE00:0003@1-3/1:4082",
                "Travel Mouse",
                Some(travel_mouse),
                SOURCE,
            )
            .usb()
            .kind(Kind::Mouse)
            .parent(RECEIVER)
            .charge(travel_charge),
            Device::new(
                "usb:DE00:0003@1-3/2:4075",
                "Wireless Keyboard",
                None,
                SOURCE,
            )
            .usb()
            .kind(Kind::Keyboard)
            .parent(RECEIVER)
            .coarse(coarse_at(ticks)),
        ];
        if ticks % WEBCAM_EVERY == WEBCAM_EVERY - 1 {
            devices.retain(|device| device.id != WEBCAM);
        }
        devices
    }
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend for DemoBackend {
    fn read(&self, _request: &ReadRequest) -> SourceRead {
        let ticks = ((self.clock.now() - self.start) / TICK_SECS)
            .floor()
            .max(0.0);
        SourceRead::ok(self.devices_at(ticks as u64))
    }
}

/// Drains linearly; once empty the device "gets recharged" to 100 % and drains
/// again, which also exercises the charging and recovery paths.
fn level_at((start, rate): Drain, ticks: f64) -> u8 {
    let drained = rate * ticks;
    let level = if drained <= start {
        start - drained
    } else {
        // Each later cycle runs from just under 100 down to exactly 0.
        let into_cycle = (drained - start) % 100.0;
        if into_cycle < 1e-9 {
            0.0
        } else {
            100.0 - into_cycle
        }
    };
    level.round().clamp(0.0, 100.0) as u8
}

/// A battery that is plugged in at `floor`, charges to 100, stays full for
/// `full_ticks`, then is unplugged and drains back to `floor`, over and over.
#[derive(Debug, Clone, Copy)]
struct Cycle {
    floor: f64,
    /// Percent gained per tick while it charges.
    charge: f64,
    full_ticks: f64,
    /// Percent lost per tick while it drains.
    drain: f64,
}

impl Cycle {
    fn charge_ticks(self) -> f64 {
        (100.0 - self.floor) / self.charge
    }

    fn period(self) -> f64 {
        self.charge_ticks() + self.full_ticks + (100.0 - self.floor) / self.drain
    }

    /// How many ticks into the cycle it is at `level`, charging or draining.
    fn offset(self, level: f64, charging: bool) -> f64 {
        if charging {
            (level - self.floor) / self.charge
        } else {
            self.charge_ticks() + self.full_ticks + (100.0 - level) / self.drain
        }
    }

    /// The level and charge `ticks` after starting `offset` ticks into the cycle.
    fn at(self, offset: f64, ticks: f64) -> (u8, Charge) {
        let into = (offset + ticks) % self.period();
        let charged = self.charge_ticks();
        let (level, charge) = if into < charged {
            (self.floor + self.charge * into, Charge::Charging)
        } else if into < charged + self.full_ticks {
            (100.0, Charge::Full)
        } else {
            let drained = self.drain * (into - charged - self.full_ticks);
            (100.0 - drained, Charge::NotCharging)
        };
        (level.round().clamp(0.0, 100.0) as u8, charge)
    }
}

/// Full → High → Normal → Low → Critical, then Full again: the word-only battery
/// drains too, and its own "Low" and "Critical" raise the alerts.
fn coarse_at(ticks: u64) -> Coarse {
    const STEPS: [Coarse; 5] = [
        Coarse::Full,
        Coarse::High,
        Coarse::Normal,
        Coarse::Low,
        Coarse::Critical,
    ];
    STEPS[(ticks / COARSE_STEP_TICKS) as usize % STEPS.len()]
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::model::Transport;

    fn backend() -> (DemoBackend, Arc<Mutex<f64>>) {
        let time = Arc::new(Mutex::new(1000.0));
        let t = Arc::clone(&time);
        (DemoBackend::with_clock(move || *t.lock().unwrap()), time)
    }

    fn read(demo: &DemoBackend) -> Vec<Device> {
        let read = demo.read(&ReadRequest::default());
        assert!(read.problems.is_empty());
        read.devices
    }

    fn levels(devices: &[Device]) -> Vec<(&str, Option<u8>, Option<Coarse>)> {
        devices
            .iter()
            .map(|d| (d.name.as_str(), d.effective_battery(), d.coarse))
            .collect()
    }

    #[test]
    fn starts_at_the_planned_levels() {
        let (demo, _) = backend();
        let devices = read(&demo);
        assert_eq!(
            levels(&devices),
            [
                ("Headphones", Some(34), None),
                ("Mouse", Some(18), None),
                ("Keyboard", Some(72), None),
                ("Earbuds", Some(22), None),
                ("Bluetooth Speaker", None, None),
                ("USB Keyboard", None, None),
                ("HD Webcam", None, None),
                ("USB Receiver", None, None),
                ("Travel Mouse", Some(46), None),
                ("Wireless Keyboard", None, Some(Coarse::Full)),
            ]
        );
        let buds = &devices[3];
        assert_eq!(buds.battery, None);
        assert_eq!(buds.components["Left"], 26);
        assert_eq!(buds.components["Case"], 60);
        assert!(devices.iter().all(|d| d.source == "demo"));
    }

    #[test]
    fn every_kind_of_row_is_there() {
        let (demo, _) = backend();
        let devices = read(&demo);
        let usb: Vec<_> = devices
            .iter()
            .filter(|d| d.transport == Transport::Usb)
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(
            usb,
            [
                "USB Keyboard",
                "HD Webcam",
                "USB Receiver",
                "Travel Mouse",
                "Wireless Keyboard"
            ]
        );
        let receiver = devices.iter().find(|d| d.receiver).unwrap();
        assert_eq!(receiver.kinds, [Kind::Mouse, Kind::Keyboard]);
        let behind: Vec<_> = devices
            .iter()
            .filter(|d| d.parent.as_deref() == Some(receiver.id.as_str()))
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(behind, ["Travel Mouse", "Wireless Keyboard"]);
        assert!(devices.iter().all(|d| !d.kinds.is_empty()));
    }

    #[test]
    fn drains_once_per_tick() {
        let (demo, time) = backend();
        *time.lock().unwrap() += TICK_SECS * 4.0;
        let devices = read(&demo);
        assert_eq!(devices[0].battery, Some(28)); // 34 - 4 × 1.5
        assert_eq!(devices[1].battery, Some(14)); // 18 - 4 × 1
        assert_eq!(devices[2].battery, Some(71)); // 72 - 4 × 0.3 = 70.8
    }

    #[test]
    fn partial_ticks_do_not_drain() {
        let (demo, time) = backend();
        *time.lock().unwrap() += TICK_SECS * 0.9;
        assert_eq!(read(&demo)[1].battery, Some(18));
    }

    #[test]
    fn recharges_after_running_empty() {
        assert_eq!(level_at((18.0, 1.0), 18.0), 0);
        assert_eq!(level_at((18.0, 1.0), 19.0), 99);
        assert_eq!(level_at((18.0, 1.0), 118.0), 0);
        assert_eq!(level_at((18.0, 1.0), 119.0), 99);
    }

    #[test]
    fn the_headphones_charge_back_slowly_without_saying_so() {
        let (demo, _) = backend();
        let headphones = |ticks| {
            let devices = demo.devices_at(ticks);
            (devices[0].battery, devices[0].charge)
        };
        // 34 % draining 1.5 a tick: empty after 22.7 ticks, then 4 a tick back up.
        assert_eq!(headphones(22), (Some(1), None));
        assert_eq!(headphones(24), (Some(5), None));
        assert_eq!(headphones(25), (Some(9), None));
        assert_eq!(headphones(47), (Some(97), None));
        assert_eq!(headphones(49), (Some(98), None));
    }

    #[test]
    fn the_travel_mouse_says_when_it_charges_and_when_its_full() {
        let (demo, _) = backend();
        let mouse = |ticks| {
            let devices = demo.devices_at(ticks);
            let mouse = devices.iter().find(|d| d.name == "Travel Mouse").unwrap();
            (mouse.battery, mouse.charge)
        };
        assert_eq!(mouse(0), (Some(46), Some(Charge::Charging)));
        assert_eq!(mouse(10), (Some(76), Some(Charge::Charging)));
        // Full from tick 18 to 28 (the ticks on the edges could go either way).
        assert_eq!(mouse(19), (Some(100), Some(Charge::Full)));
        assert_eq!(mouse(27), (Some(100), Some(Charge::Full)));
        assert_eq!(mouse(30), (Some(99), Some(Charge::NotCharging)));
        // Down to 5 % 190 ticks later, at tick 218, then on the charger again.
        assert_eq!(mouse(216), (Some(6), Some(Charge::NotCharging)));
        assert_eq!(mouse(219), (Some(8), Some(Charge::Charging)));
        assert_eq!(mouse(221), (Some(14), Some(Charge::Charging)));
    }

    #[test]
    fn a_cycle_runs_charge_full_drain_and_over_again() {
        let cycle = Cycle {
            floor: 0.0,
            charge: 10.0,
            full_ticks: 2.0,
            drain: 5.0,
        };
        assert_eq!(cycle.period(), 32.0);
        assert_eq!(cycle.at(0.0, 0.0), (0, Charge::Charging));
        assert_eq!(cycle.at(0.0, 5.0), (50, Charge::Charging));
        assert_eq!(cycle.at(0.0, 10.0), (100, Charge::Full));
        assert_eq!(cycle.at(0.0, 12.0), (100, Charge::NotCharging));
        assert_eq!(cycle.at(0.0, 22.0), (50, Charge::NotCharging));
        assert_eq!(cycle.at(0.0, 32.0), (0, Charge::Charging));
        assert_eq!(cycle.offset(50.0, true), 5.0);
        assert_eq!(cycle.offset(50.0, false), 22.0);
    }

    #[test]
    fn the_word_only_battery_steps_down_and_starts_over() {
        let words: Vec<_> = (0..6)
            .map(|step| coarse_at(step * COARSE_STEP_TICKS))
            .collect();
        assert_eq!(
            words,
            [
                Coarse::Full,
                Coarse::High,
                Coarse::Normal,
                Coarse::Low,
                Coarse::Critical,
                Coarse::Full
            ]
        );
        assert_eq!(coarse_at(COARSE_STEP_TICKS - 1), Coarse::Full);
    }

    #[test]
    fn the_webcam_drops_out_for_one_tick() {
        let (demo, _) = backend();
        let has_webcam = |ticks: u64| demo.devices_at(ticks).iter().any(|d| d.id == WEBCAM);
        assert!(has_webcam(0));
        assert!(has_webcam(WEBCAM_EVERY - 2));
        assert!(!has_webcam(WEBCAM_EVERY - 1));
        assert!(has_webcam(WEBCAM_EVERY));
        assert!(!has_webcam(2 * WEBCAM_EVERY - 1));
    }
}
