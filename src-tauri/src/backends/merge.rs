//! Merges what every source found into one reading (PLAN §3.2). Pure.
//!
//! - A device reported by more than one source is listed once: the first source wins
//!   for everything but the levels, and the lowest level wins. Within a source, each
//!   backend keeps its own merge rules (on macOS, IOKit's level wins over
//!   `system_profiler`'s).
//! - Each `parent` must point at a listed device. An exact id stays; a `usb:VVVV:PPPP`
//!   hint becomes the first listed USB device with that VID:PID; anything else is
//!   dropped, so the device is listed on its own.
//! - Problems keep the source they came from.

use std::collections::{HashMap, HashSet};

use super::{Problem, Reading, SourceKind, SourceRead};
use crate::model::Device;

pub fn merge(reads: Vec<(SourceKind, SourceRead)>) -> Reading {
    let mut devices: Vec<Device> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut problems = Vec::new();
    for (source, read) in reads {
        problems.extend(
            read.problems
                .into_iter()
                .map(|message| Problem { source, message }),
        );
        for device in read.devices {
            match index.get(&device.id) {
                Some(&i) => absorb(&mut devices[i], device),
                None => {
                    index.insert(device.id.clone(), devices.len());
                    devices.push(device);
                }
            }
        }
    }
    resolve_parents(&mut devices);
    Reading { devices, problems }
}

/// Folds a later source's report of the same device into the kept one.
fn absorb(kept: &mut Device, other: Device) {
    kept.battery = match (kept.battery, other.battery) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    kept.coarse = kept.coarse.or(other.coarse);
    for (name, level) in other.components {
        kept.components
            .entry(name)
            .and_modify(|kept| *kept = (*kept).min(level))
            .or_insert(level);
    }
}

fn resolve_parents(devices: &mut [Device]) {
    let ids: HashSet<String> = devices.iter().map(|d| d.id.clone()).collect();
    let in_order: Vec<String> = devices.iter().map(|d| d.id.clone()).collect();
    for device in devices.iter_mut() {
        let Some(parent) = device.parent.take() else {
            continue;
        };
        device.parent = if parent == device.id {
            None
        } else if ids.contains(&parent) {
            Some(parent)
        } else if is_usb_hint(&parent) {
            let prefix = format!("{parent}@");
            in_order
                .iter()
                .find(|id| id.starts_with(&prefix) && **id != device.id)
                .cloned()
        } else {
            None
        };
    }
}

/// `usb:VVVV:PPPP` without the `@location` part of a full USB id.
fn is_usb_hint(parent: &str) -> bool {
    parent.starts_with("usb:") && !parent.contains('@')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Coarse, Kind};

    fn bt(id: &str, name: &str, battery: Option<u8>) -> Device {
        Device::new(id, name, battery, "test")
    }

    fn ids(reading: &Reading) -> Vec<&str> {
        reading.devices.iter().map(|d| d.id.as_str()).collect()
    }

    #[test]
    fn devices_keep_their_order_and_problems_their_source() {
        let reading = merge(vec![
            (
                SourceKind::Usb,
                SourceRead {
                    devices: vec![bt("u1", "Webcam", None).usb()],
                    problems: vec!["Couldn't read one device".into()],
                },
            ),
            (
                SourceKind::Bluetooth,
                SourceRead::ok(vec![bt("b1", "Mouse", Some(5))]),
            ),
        ]);
        assert_eq!(ids(&reading), ["u1", "b1"]);
        assert_eq!(
            reading.problems,
            [Problem {
                source: SourceKind::Usb,
                message: "Couldn't read one device".into()
            }]
        );
    }

    #[test]
    fn the_first_source_wins_but_the_lowest_level_wins() {
        let first = bt("AA", "MX Master 3", Some(60))
            .kind(Kind::Mouse)
            .with_component("Left", 50);
        let second = bt("AA", "Mouse", Some(40))
            .kind(Kind::Keyboard)
            .with_component("Left", 70)
            .with_component("Case", 30);
        let reading = merge(vec![
            (SourceKind::Bluetooth, SourceRead::ok(vec![first])),
            (SourceKind::Usb, SourceRead::ok(vec![second])),
        ]);
        assert_eq!(reading.devices.len(), 1);
        let d = &reading.devices[0];
        assert_eq!(d.name, "MX Master 3");
        assert_eq!(d.kinds, [Kind::Mouse]);
        assert_eq!(d.battery, Some(40));
        assert_eq!(d.components["Left"], 50);
        assert_eq!(d.components["Case"], 30);
    }

    #[test]
    fn a_level_or_word_fills_a_gap() {
        let reading = merge(vec![
            (
                SourceKind::Usb,
                SourceRead::ok(vec![bt("k", "Keyboard", None)]),
            ),
            (
                SourceKind::Bluetooth,
                SourceRead::ok(vec![bt("k", "Keyboard", None).coarse(Coarse::Low)]),
            ),
        ]);
        assert_eq!(reading.devices[0].coarse, Some(Coarse::Low));
    }

    #[test]
    fn parents_resolve_to_listed_devices() {
        let receiver = bt("usb:03F0:0AB5@1-2", "HyperX dongle", None)
            .usb()
            .receiver();
        let reading = merge(vec![
            (SourceKind::Usb, SourceRead::ok(vec![receiver])),
            (
                SourceKind::Usb,
                SourceRead::ok(vec![
                    // A hint resolves to the first USB device with that VID:PID.
                    bt("hedgehog-case:03F0:0AB5", "Mouse", Some(80)).parent("usb:03F0:0AB5"),
                    // An exact id stays.
                    bt("usb:03F0:0AB5@1-2/1:4082", "Keyboard", None).parent("usb:03F0:0AB5@1-2"),
                    // Neither listed nor a hint: listed on its own.
                    bt("x", "Orphan", None).parent("gone"),
                    bt("y", "Orphan hint", None).parent("usb:046D:C52B"),
                    bt("z", "Self", None).parent("z"),
                ]),
            ),
        ]);
        let parents: Vec<_> = reading
            .devices
            .iter()
            .map(|d| (d.id.as_str(), d.parent.as_deref()))
            .collect();
        assert_eq!(
            parents,
            [
                ("usb:03F0:0AB5@1-2", None),
                ("hedgehog-case:03F0:0AB5", Some("usb:03F0:0AB5@1-2")),
                ("usb:03F0:0AB5@1-2/1:4082", Some("usb:03F0:0AB5@1-2")),
                ("x", None),
                ("y", None),
                ("z", None),
            ]
        );
    }

    #[test]
    fn a_hint_never_points_at_the_device_itself() {
        let reading = merge(vec![(
            SourceKind::Usb,
            SourceRead::ok(vec![
                bt("usb:046D:C52B@1-1", "Receiver", None).parent("usb:046D:C52B"),
            ]),
        )]);
        assert_eq!(reading.devices[0].parent, None);
    }

    #[test]
    fn the_same_input_gives_the_same_output() {
        let reads = || {
            vec![
                (
                    SourceKind::Usb,
                    SourceRead::ok(vec![bt("b", "B", None), bt("a", "A", Some(3))]),
                ),
                (
                    SourceKind::Bluetooth,
                    SourceRead::ok(vec![bt("a", "A2", Some(9))]),
                ),
            ]
        };
        assert_eq!(merge(reads()), merge(reads()));
    }
}
