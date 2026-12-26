//! Linux: what sysfs says about a USB device (PLAN §4.1, §4.2), all readable without
//! root or udev rules.
//!
//! - **Built in.** Each USB device's `removable` attribute says whether the port it is
//!   plugged into is "removable" (a port outside the case), "fixed" (wired inside the
//!   machine) or "unknown" (the firmware didn't say, common on desktops). A device and
//!   every hub up to the root hub are checked: one removable port on the way makes it
//!   external, as does a device on an external hub; otherwise a fixed port makes it
//!   built in; when no port says, nobody knows, and the device shows.
//! - **HID.** Each interface of the device has its HID device folder
//!   (`0003:046D:C52B.0003`), whose `report_descriptor` gives the device's usages. A
//!   HID device folder inside one of those is a device the kernel found behind a
//!   receiver (hid-logitech-dj): its `uevent` names it, and its power_supply says
//!   whether it is on and how full it is. A power_supply on an interface's own HID
//!   device is the device's own battery (a headset's dongle, a wired controller).
//!   Only HID devices on the USB bus (`0003`) count: Bluetooth ones (`0005`) belong to
//!   the Bluetooth source.

use std::path::{Path, PathBuf};

use super::descriptor::top_level_usages;
use super::{Child, PowerSupply, add_usage};
use crate::backends::kind::HidUsage;
use crate::backends::sysfs::{folders, is_hid_device, power_supply, read, uevent};

/// Where sysfs lists USB devices, by name (`1-3.1`, `usb1`…).
#[cfg(target_os = "linux")]
const DEVICES: &str = "/sys/bus/usb/devices";

/// Nothing to prepare: each device's folders are read on their own.
#[cfg(target_os = "linux")]
pub struct Extras;

#[cfg(target_os = "linux")]
impl Extras {
    pub fn new(_listed: &[nusb::DeviceInfo]) -> Self {
        Self
    }

    /// Whether the device is built in, and its HID side.
    pub fn apply(&self, device: &nusb::DeviceInfo, info: &mut super::UsbInfo) {
        info.built_in = built_in(Path::new(DEVICES), device.busnum(), device.port_chain());
        let hid = hid(device.sysfs_path());
        for problem in &hid.problems {
            crate::backends::note_once("usb", problem);
        }
        info.hid_usages = hid.usages;
        info.battery = hid.battery;
        info.split = hid.split;
        info.children = hid.children;
    }
}

/// The HID side of one USB device.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Hid {
    /// The top-level usages of the HID devices on its interfaces.
    pub usages: Vec<HidUsage>,
    /// A battery of the device's own.
    pub battery: Option<PowerSupply>,
    /// The kernel found devices behind it, shown or not.
    pub split: bool,
    /// Those devices, by slot.
    pub children: Vec<Child>,
    /// Reads that failed for another reason than the file being gone, for the log.
    /// They name no path: a power_supply folder's name can hold a device's address.
    pub problems: Vec<String>,
}

/// The HID side of the USB device whose sysfs folder is `device` (`…/1-2`).
pub fn hid(device: &Path) -> Hid {
    let mut hid = Hid::default();
    let Some(name) = device.file_name().and_then(|name| name.to_str()) else {
        return hid;
    };
    // Its interfaces: `1-2:1.0`, `1-2:1.1`… (`1-2.1` would be a device on a hub).
    let prefix = format!("{name}:");
    let interfaces: Vec<PathBuf> = folders(device, &mut hid.problems)
        .into_iter()
        .filter(|(name, _)| name.starts_with(&prefix))
        .map(|(_, path)| path)
        .collect();
    for interface in interfaces {
        for hid_device in usb_hid_devices(&interface, &mut hid.problems) {
            for usage in usages(&hid_device, &mut hid.problems) {
                add_usage(&mut hid.usages, usage);
            }
            if hid.battery.is_none() {
                hid.battery = power_supply(&hid_device, &mut hid.problems);
            }
            for inner in usb_hid_devices(&hid_device, &mut hid.problems) {
                hid.split = true;
                hid.children.extend(child(&inner, &mut hid.problems));
            }
        }
    }
    hid.children
        .sort_by_key(|child| (child.slot, child.product_id));
    hid
}

/// A device the kernel found behind a receiver. Without its product ID or its slot it
/// can't have a stable id, and doesn't show.
fn child(folder: &Path, problems: &mut Vec<String>) -> Option<Child> {
    let values = uevent(folder, &["HID_ID", "HID_PHYS", "HID_NAME"], problems)?;
    let [id, phys, name] = <[Option<String>; 3]>::try_from(values).ok()?;
    Some(Child {
        product_id: hid_id_product(&id?)?,
        slot: phys_slot(&phys?)?,
        name: name.unwrap_or_default(),
        usages: usages(folder, problems),
        power: power_supply(folder, problems),
    })
}

/// The product ID in a `HID_ID` (`0003:0000046D:00004082`).
fn hid_id_product(value: &str) -> Option<u16> {
    let product = value.trim().split(':').nth(2)?;
    u16::try_from(u32::from_str_radix(product, 16).ok()?).ok()
}

/// The receiver's slot at the end of a `HID_PHYS` (`usb-0000:00:14.0-2/input2:1`).
fn phys_slot(value: &str) -> Option<u8> {
    value.trim().rsplit_once(':')?.1.parse().ok()
}

/// The top-level usages in a HID device's `report_descriptor`.
fn usages(folder: &Path, problems: &mut Vec<String>) -> Vec<HidUsage> {
    read(
        &folder.join("report_descriptor"),
        "a HID report descriptor",
        problems,
    )
    .map(|descriptor| top_level_usages(&descriptor))
    .unwrap_or_default()
}

/// The USB HID device folders in `folder` (`0003:046D:C52B.0003`), by name.
fn usb_hid_devices(folder: &Path, problems: &mut Vec<String>) -> Vec<PathBuf> {
    folders(folder, problems)
        .into_iter()
        .filter(|(name, _)| is_hid_device(name, "0003"))
        .map(|(_, path)| path)
        .collect()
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
    use super::*;
    use crate::backends::sysfs::Fixture;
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

    const MOUSE: &[u8] = &[0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0xC0];
    const KEYBOARD: &[u8] = &[0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0xC0];
    const VENDOR: &[u8] = &[0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x01, 0xC0];
    const CONSUMER: &[u8] = &[0x05, 0x0C, 0x09, 0x01, 0xA1, 0x01, 0xC0];

    /// A Unifying receiver on port 2 with three paired devices: a mouse that is on,
    /// a keyboard that is off, and one that never connected (no power_supply).
    fn receiver() -> Fixture {
        const IF2: &str = "1-2/1-2:1.2/0003:046D:C52B.0003";
        const MX: &str = "1-2/1-2:1.2/0003:046D:C52B.0003/0003:046D:4082.0005";
        const K400: &str = "1-2/1-2:1.2/0003:046D:C52B.0003/0003:046D:4024.0006";
        const M510: &str = "1-2/1-2:1.2/0003:046D:C52B.0003/0003:046D:4051.0007";
        let mx_uevent = "DRIVER=logitech-hidpp-device\nHID_ID=0003:0000046D:00004082\n\
            HID_NAME=Logitech MX Master 3\nHID_PHYS=usb-0000:00:14.0-2/input2:2\n\
            HID_UNIQ=4082-00-00-00-00\nMODALIAS=hid:b0003g0102v0000046Dp00004082\n";
        let k400_uevent = "HID_ID=0003:0000046D:00004024\nHID_NAME=Logitech Wireless \
            Device PID:4024\nHID_PHYS=usb-0000:00:14.0-2/input2:1\n";
        let m510_uevent = "HID_ID=0003:0000046D:00004051\nHID_NAME=Logitech M510\n\
            HID_PHYS=usb-0000:00:14.0-2/input2:3\n";
        let k400_descriptor = [KEYBOARD, CONSUMER].concat();
        let files: Vec<(String, &[u8])> = vec![
            (
                "1-2/1-2:1.0/0003:046D:C52B.0001/report_descriptor".into(),
                KEYBOARD,
            ),
            (
                "1-2/1-2:1.1/0003:046D:C52B.0002/report_descriptor".into(),
                MOUSE,
            ),
            (format!("{IF2}/report_descriptor"), VENDOR),
            (format!("{IF2}/hidraw/hidraw2/dev"), b"241:2\n"),
            (format!("{MX}/uevent"), mx_uevent.as_bytes()),
            (format!("{MX}/report_descriptor"), MOUSE),
            (format!("{MX}/power_supply/hidpp_battery_0/online"), b"1\n"),
            (
                format!("{MX}/power_supply/hidpp_battery_0/status"),
                b"Charging\n",
            ),
            (
                format!("{MX}/power_supply/hidpp_battery_0/capacity"),
                b"85\n",
            ),
            (
                format!("{MX}/power_supply/hidpp_battery_0/scope"),
                b"Device\n",
            ),
            (
                format!("{MX}/power_supply/hidpp_battery_0/model_name"),
                b"MX Master 3\n",
            ),
            (format!("{K400}/uevent"), k400_uevent.as_bytes()),
            (format!("{K400}/report_descriptor"), &k400_descriptor),
            (
                format!("{K400}/power_supply/hidpp_battery_1/online"),
                b"0\n",
            ),
            (
                format!("{K400}/power_supply/hidpp_battery_1/capacity_level"),
                b"Unknown\n",
            ),
            (
                format!("{K400}/power_supply/hidpp_battery_1/scope"),
                b"Device\n",
            ),
            (
                format!("{K400}/power_supply/hidpp_battery_1/model_name"),
                b"K400 Plus\n",
            ),
            (format!("{M510}/uevent"), m510_uevent.as_bytes()),
            (format!("{M510}/report_descriptor"), MOUSE),
            ("1-2/power/control".into(), b"on\n"),
        ];
        let files: Vec<(&str, &[u8])> = files.iter().map(|(p, b)| (p.as_str(), *b)).collect();
        Fixture::files("receiver", &files)
    }

    #[test]
    fn a_receivers_children_come_with_their_names_kinds_and_power() {
        let sysfs = receiver();
        let hid = hid(&sysfs.0.join("1-2"));
        assert!(hid.split);
        assert!(hid.problems.is_empty(), "{:?}", hid.problems);
        assert_eq!(
            hid.usages,
            [
                HidUsage::new(0x01, 0x06),
                HidUsage::new(0x01, 0x02),
                HidUsage::new(0xFF00, 0x01)
            ]
        );
        assert_eq!(hid.battery, None);
        let summary: Vec<(u8, u16, &str)> = hid
            .children
            .iter()
            .map(|c| (c.slot, c.product_id, c.name.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (1, 0x4024, "Logitech Wireless Device PID:4024"),
                (2, 0x4082, "Logitech MX Master 3"),
                (3, 0x4051, "Logitech M510"),
            ]
        );
        let [k400, mx, m510] = &hid.children[..] else {
            unreachable!()
        };
        assert_eq!(
            k400.usages,
            [HidUsage::new(0x01, 0x06), HidUsage::new(0x0C, 0x01)]
        );
        assert_eq!(
            k400.power,
            Some(PowerSupply {
                online: Some(false),
                capacity: None,
                level: Some("Unknown".into()),
                model_name: Some("K400 Plus".into()),
                status: None,
            })
        );
        assert_eq!(mx.usages, [HidUsage::new(0x01, 0x02)]);
        assert_eq!(
            mx.power,
            Some(PowerSupply {
                online: Some(true),
                capacity: Some(85),
                level: None,
                model_name: Some("MX Master 3".into()),
                status: Some("Charging".into()),
            })
        );
        assert_eq!(m510.power, None);
    }

    #[test]
    fn a_receivers_children_become_rows_under_it() {
        let sysfs = receiver();
        let hid = hid(&sysfs.0.join("1-2"));
        let info = super::super::UsbInfo {
            vendor_id: 0x046D,
            product_id: 0xC52B,
            product: Some("USB Receiver".into()),
            bus_id: "1".into(),
            port_chain: vec![2],
            hid_usages: hid.usages,
            split: hid.split,
            children: hid.children,
            ..Default::default()
        };
        let rows = super::super::devices(&[info], false);
        let ids: Vec<&str> = rows.iter().map(|d| d.id.as_str()).collect();
        // The K400 is off and the M510 has no power_supply.
        assert_eq!(ids, ["usb:046D:C52B@1-2", "usb:046D:C52B@1-2/2:4082"]);
        assert_eq!(rows[1].name, "Logitech MX Master 3");
        assert_eq!(rows[1].battery, Some(85));
        assert_eq!(rows[1].charge, Some(crate::model::Charge::Charging));
    }

    #[test]
    fn a_devices_own_battery_and_usages_come_from_its_interfaces() {
        // A headset's dongle: audio interfaces, and a HID interface with a battery.
        // A Bluetooth HID device on bus 0005, a System-scope supply and one whose
        // battery isn't there are left out.
        const HID: &str = "3-1/3-1:1.3/0003:1038:12AD.0009";
        let telephony: &[u8] = &[0x05, 0x0B, 0x09, 0x05, 0xA1, 0x01, 0xC0];
        let sysfs = Fixture::files(
            "own",
            &[
                ("3-1/3-1:1.0/", &[]),
                ("3-1/3-1:1.1/", &[]),
                (
                    &format!("{HID}/report_descriptor"),
                    &[CONSUMER, telephony].concat(),
                ),
                (&format!("{HID}/power_supply/a/scope"), b"System\n"),
                (&format!("{HID}/power_supply/a/capacity"), b"5\n"),
                (&format!("{HID}/power_supply/b/present"), b"0\n"),
                (&format!("{HID}/power_supply/b/capacity"), b"6\n"),
                (&format!("{HID}/power_supply/c/capacity"), b"65\n"),
                (&format!("{HID}/power_supply/d/capacity"), b"7\n"),
                ("3-1/3-1:1.3/0005:054C:0CE6.0001/report_descriptor", MOUSE),
                (
                    "3-1/3-1:1.3/0005:054C:0CE6.0001/power_supply/e/capacity",
                    b"8\n",
                ),
                // Not one of its interfaces: a device on a hub port.
                (
                    "3-1/3-1.4/3-1.4:1.0/0003:046D:C08B.0002/report_descriptor",
                    MOUSE,
                ),
            ],
        );
        let hid = hid(&sysfs.0.join("3-1"));
        assert!(!hid.split);
        assert!(hid.children.is_empty());
        assert_eq!(
            hid.usages,
            [HidUsage::new(0x0C, 0x01), HidUsage::new(0x0B, 0x05)]
        );
        assert_eq!(hid.battery.and_then(|b| b.capacity), Some(65));
    }

    #[test]
    fn children_without_an_id_or_slot_dont_count_but_split_the_receiver() {
        const IF: &str = "1-4/1-4:1.2/0003:046D:C548.0004";
        let sysfs = Fixture::files(
            "noslot",
            &[
                (&format!("{IF}/report_descriptor"), VENDOR),
                (
                    &format!("{IF}/0003:046D:B034.0008/uevent"),
                    b"HID_ID=0003:0000046D:0000B034\nHID_PHYS=usb-0000:00:14.0-4/input2\n",
                ),
                (
                    &format!("{IF}/0003:046D:B035.0009/uevent"),
                    b"HID_PHYS=usb-0000:00:14.0-4/input2:2\n",
                ),
            ],
        );
        let hid = hid(&sysfs.0.join("1-4"));
        assert!(hid.split);
        assert!(hid.children.is_empty());
    }

    #[test]
    fn a_missing_device_reads_as_nothing_without_problems() {
        let hid = hid(Path::new("/nonexistent/plug-me-maybe/1-9"));
        assert_eq!(hid, Hid::default());
    }

    #[test]
    fn uevent_values_parse() {
        assert_eq!(hid_id_product("0003:0000046D:00004082"), Some(0x4082));
        assert_eq!(hid_id_product("0003:0000046D:0001C52B"), None);
        assert_eq!(hid_id_product("0003:0000046D"), None);
        assert_eq!(phys_slot("usb-0000:00:14.0-2/input2:1"), Some(1));
        assert_eq!(phys_slot("usb-0000:00:14.0-2/input2:6\n"), Some(6));
        assert_eq!(phys_slot("usb-0000:00:14.0-2/input2"), None);
        assert_eq!(phys_slot(""), None);
    }

    #[test]
    fn the_walk_reads_each_port_up_to_the_root_hub() {
        let sysfs = Fixture::files(
            "walk",
            &[
                // The root hub says nothing about the case: never asked.
                ("usb1/removable", b"fixed\n"),
                // A built-in hub with the webcam inside and an outside port.
                ("1-4/removable", b"fixed\n"),
                ("1-4.1/removable", b"fixed\n"),
                ("1-4.2/removable", b"removable\n"),
                // A desktop that doesn't say.
                ("1-2/removable", b"unknown\n"),
                // An external hub (no attribute on old kernels) on an outside port.
                ("1-3/removable", b"removable\n"),
                ("1-3.1/removable", b"unknown\n"),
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
