//! Linux: whether a USB device is built in, from sysfs (PLAN §4.1).
//!
//! Each USB device's `removable` attribute says whether the port it is plugged into is
//! "removable" (a port outside the case), "fixed" (wired inside the machine) or
//! "unknown" (the firmware didn't say, common on desktops). A device and every hub up
//! to the root hub are checked: one removable port on the way makes it external, as
//! does a device on an external hub; otherwise a fixed port makes it built in; when no
//! port says, nobody knows, and the device shows.

use std::path::Path;

/// Where sysfs lists USB devices, by name (`1-3.1`, `usb1`…).
#[cfg(target_os = "linux")]
const DEVICES: &str = "/sys/bus/usb/devices";

/// Nothing to prepare: each device's ports are read on their own.
#[cfg(target_os = "linux")]
pub struct Extras;

#[cfg(target_os = "linux")]
impl Extras {
    pub fn new() -> Self {
        Self
    }

    /// Whether the device is built in.
    pub fn apply(&self, device: &nusb::DeviceInfo, info: &mut super::UsbInfo) {
        info.built_in = built_in(Path::new(DEVICES), device.busnum(), device.port_chain());
    }
}

/// What one port's `removable` attribute says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Port {
    Removable,
    Fixed,
    Unknown,
}

/// Whether the device on bus `busnum` at `port_chain` is built in, from the
/// `removable` attributes under `devices`; `None` when no port says.
pub fn built_in(devices: &Path, busnum: u8, port_chain: &[u8]) -> Option<bool> {
    verdict((1..=port_chain.len()).rev().map(|depth| {
        let name = sysfs_name(busnum, &port_chain[..depth]);
        let answer = std::fs::read_to_string(devices.join(name).join("removable"));
        answer.map_or(Port::Unknown, |text| parse(&text))
    }))
}

/// The sysfs name of the device on bus `busnum` at `port_chain`: `1-3.1` for port 1
/// of the hub on port 3 of bus 1. Root hubs (`usb1`) have no port chain, so they are
/// never asked: their attribute says nothing about the case.
fn sysfs_name(busnum: u8, port_chain: &[u8]) -> String {
    let ports: Vec<String> = port_chain.iter().map(u8::to_string).collect();
    format!("{busnum}-{}", ports.join("."))
}

fn parse(text: &str) -> Port {
    match text.trim() {
        "removable" => Port::Removable,
        "fixed" => Port::Fixed,
        _ => Port::Unknown,
    }
}

/// One removable port on the way → external; otherwise one fixed port → built in;
/// otherwise unknown.
fn verdict(ports: impl IntoIterator<Item = Port>) -> Option<bool> {
    let mut fixed = false;
    for port in ports {
        match port {
            Port::Removable => return Some(false),
            Port::Fixed => fixed = true,
            Port::Unknown => {}
        }
    }
    fixed.then_some(true)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use Port::{Fixed, Removable as Rem, Unknown};

    #[test]
    fn one_removable_port_makes_it_external() {
        assert_eq!(verdict([Rem]), Some(false));
        assert_eq!(verdict([Fixed, Rem]), Some(false));
        assert_eq!(verdict([Unknown, Fixed, Rem]), Some(false));
        assert_eq!(verdict([Rem, Fixed]), Some(false));
    }

    #[test]
    fn fixed_ports_make_it_built_in_and_silence_shows_it() {
        assert_eq!(verdict([Fixed]), Some(true));
        assert_eq!(verdict([Unknown, Fixed]), Some(true));
        assert_eq!(verdict([Unknown, Unknown]), None);
        assert_eq!(verdict([]), None);
    }

    #[test]
    fn names_follow_the_port_chain() {
        assert_eq!(sysfs_name(1, &[3]), "1-3");
        assert_eq!(sysfs_name(2, &[3, 1, 4]), "2-3.1.4");
    }

    #[test]
    fn attributes_parse() {
        assert_eq!(parse("removable\n"), Rem);
        assert_eq!(parse("fixed\n"), Fixed);
        assert_eq!(parse("unknown\n"), Unknown);
        assert_eq!(parse(""), Unknown);
    }

    /// A sysfs-like folder, removed on drop.
    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str, attributes: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir()
                .join(format!("plug-me-maybe-sysfs-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for (device, removable) in attributes {
                let dir = root.join(device);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("removable"), format!("{removable}\n")).unwrap();
            }
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_walk_reads_each_port_up_to_the_root_hub() {
        let sysfs = Fixture::new(
            "walk",
            &[
                // The root hub says nothing about the case: never asked.
                ("usb1", "fixed"),
                // A built-in hub with the webcam inside and an outside port.
                ("1-4", "fixed"),
                ("1-4.1", "fixed"),
                ("1-4.2", "removable"),
                // A desktop that doesn't say.
                ("1-2", "unknown"),
                // An external hub (no attribute on old kernels) on an outside port.
                ("1-3", "removable"),
                ("1-3.1", "unknown"),
            ],
        );
        let dir = &sysfs.0;
        assert_eq!(built_in(dir, 1, &[4, 1]), Some(true), "webcam");
        assert_eq!(built_in(dir, 1, &[4, 2]), Some(false), "outside port");
        assert_eq!(built_in(dir, 1, &[2]), None, "desktop");
        assert_eq!(built_in(dir, 1, &[3, 1]), Some(false), "on an external hub");
        assert_eq!(built_in(dir, 1, &[3, 2]), Some(false), "missing attribute");
        assert_eq!(built_in(dir, 1, &[]), None, "no port chain");
        assert_eq!(built_in(dir, 9, &[1]), None, "no such bus");
    }
}
