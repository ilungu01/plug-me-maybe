//! Fake devices that drain quickly, for developing the UI without hardware
//! (`--demo`). Levels are a pure function of elapsed time, so extra reads
//! (e.g. *Refresh now*) don't speed up the drain.

use super::{Backend, ReadRequest};
use crate::model::Device;
use crate::monitor::{Clock, SystemClock};

/// One drain step every this many seconds.
pub const TICK_SECS: f64 = 3.0;

const SOURCE: &str = "demo";

/// `(start level, drain per tick)`.
type Drain = (f64, f64);

struct Spec {
    id: &'static str,
    name: &'static str,
    main: Option<Drain>,
    components: &'static [(&'static str, Drain)],
}

const DEVICES: &[Spec] = &[
    Spec {
        id: "00:DE:00:00:00:01",
        name: "Headphones",
        main: Some((34.0, 1.5)),
        components: &[],
    },
    Spec {
        id: "00:DE:00:00:00:02",
        name: "Mouse",
        main: Some((18.0, 1.0)),
        components: &[],
    },
    Spec {
        id: "00:DE:00:00:00:03",
        name: "Keyboard",
        main: Some((72.0, 0.3)),
        components: &[],
    },
    Spec {
        id: "00:DE:00:00:00:04",
        name: "Earbuds",
        main: None,
        components: &[
            ("Left", (26.0, 0.8)),
            ("Right", (22.0, 1.0)),
            ("Case", (60.0, 0.25)),
        ],
    },
];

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

    fn devices_at(&self, ticks: f64) -> Vec<Device> {
        DEVICES
            .iter()
            .map(|spec| {
                let mut device = Device::new(
                    spec.id,
                    spec.name,
                    spec.main.map(|drain| level_at(drain, ticks)),
                    SOURCE,
                );
                for &(name, drain) in spec.components {
                    device = device.with_component(name, level_at(drain, ticks));
                }
                device
            })
            .collect()
    }
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend for DemoBackend {
    fn read(&self, _request: &ReadRequest) -> anyhow::Result<Vec<Device>> {
        let ticks = ((self.clock.now() - self.start) / TICK_SECS)
            .floor()
            .max(0.0);
        Ok(self.devices_at(ticks))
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    fn backend() -> (DemoBackend, Arc<Mutex<f64>>) {
        let time = Arc::new(Mutex::new(1000.0));
        let t = Arc::clone(&time);
        (DemoBackend::with_clock(move || *t.lock().unwrap()), time)
    }

    fn levels(devices: &[Device]) -> Vec<(String, Option<u8>)> {
        devices
            .iter()
            .map(|d| (d.name.clone(), d.effective_battery()))
            .collect()
    }

    #[test]
    fn starts_at_the_planned_levels() {
        let (demo, _) = backend();
        let devices = demo.read(&ReadRequest::default()).unwrap();
        assert_eq!(
            levels(&devices),
            [
                ("Headphones".to_owned(), Some(34)),
                ("Mouse".to_owned(), Some(18)),
                ("Keyboard".to_owned(), Some(72)),
                ("Earbuds".to_owned(), Some(22)),
            ]
        );
        let buds = &devices[3];
        assert_eq!(buds.battery, None);
        assert_eq!(buds.components["Left"], 26);
        assert_eq!(buds.components["Case"], 60);
        assert!(devices.iter().all(|d| d.source == "demo"));
    }

    #[test]
    fn drains_once_per_tick() {
        let (demo, time) = backend();
        *time.lock().unwrap() += TICK_SECS * 4.0;
        let devices = demo.read(&ReadRequest::default()).unwrap();
        assert_eq!(devices[0].battery, Some(28)); // 34 - 4 × 1.5
        assert_eq!(devices[1].battery, Some(14)); // 18 - 4 × 1
        assert_eq!(devices[2].battery, Some(71)); // 72 - 4 × 0.3 = 70.8
    }

    #[test]
    fn partial_ticks_do_not_drain() {
        let (demo, time) = backend();
        *time.lock().unwrap() += TICK_SECS * 0.9;
        assert_eq!(
            demo.read(&ReadRequest::default()).unwrap()[1].battery,
            Some(18)
        );
    }

    #[test]
    fn recharges_after_running_empty() {
        assert_eq!(level_at((18.0, 1.0), 18.0), 0);
        assert_eq!(level_at((18.0, 1.0), 19.0), 99);
        assert_eq!(level_at((18.0, 1.0), 118.0), 0);
        assert_eq!(level_at((18.0, 1.0), 119.0), 99);
    }
}
