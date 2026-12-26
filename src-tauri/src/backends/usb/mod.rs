//! USB devices (PLAN §4.1, §4.2).
//!
//! - `list`: the USB source. nusb's listing on every read and its plug/unplug watch,
//!   on every OS, with each OS's extras (`linux.rs`, `windows.rs`, `macos.rs`):
//!   whether a device is built in, its HID usages, on macOS the device's own name, and
//!   on Linux the devices the kernel found behind a receiver and the batteries it reads.
//! - `descriptor`: the HID report descriptor walker that Linux needs.
//! - This file is pure: what the listing found ([`UsbInfo`]) becomes rows. It has the
//!   hide rules, the built-in filter, names, kinds, receivers and ids, and the curated
//!   tables.
//! - `hedgehog`: on Windows, the HyperX mouse behind its dongle, a source of its own.

#[cfg(any(target_os = "linux", test))]
mod descriptor;
#[cfg(any(windows, test))]
pub mod hedgehog;
#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
pub mod list;
#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(any(windows, test))]
mod windows;

use std::collections::HashMap;

use super::kind::{HidUsage, UsbClass, kinds_from_hid_usages, kinds_of_usb_device};
use crate::model::{Charge, Coarse, Device, Kind};

pub const SOURCE: &str = "usb";

/// One listed USB device, as the listing and the OS's extras describe it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    /// The device's own class, subclass and protocol.
    pub class: UsbClass,
    /// Its interfaces'; empty when the OS couldn't read them.
    pub interfaces: Vec<UsbClass>,
    /// The product string the OS keeps for it, as it is.
    pub product: Option<String>,
    /// Where it is plugged in: the bus, and the ports from the bus to the device.
    pub bus_id: String,
    pub port_chain: Vec<u8>,
    /// Where it is plugged in when the port chain is empty (see [`id`]).
    pub fallback_location: String,
    /// Whether the OS says it is built in; `None` when the OS can't tell.
    pub built_in: Option<bool>,
    /// The usages of its HID top-level collections.
    pub hid_usages: Vec<HidUsage>,
    /// Linux: the kernel split it into the devices behind it, so it is a receiver,
    /// whichever of them are on.
    pub split: bool,
    /// Linux: the devices behind it.
    pub children: Vec<Child>,
    /// Linux: a battery the device reports itself (a headset's dongle, a wired
    /// controller).
    pub battery: Option<PowerSupply>,
}

/// A device the Linux kernel found behind a receiver (PLAN §4.2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Child {
    /// The receiver's slot for it: the trailing `:N` of its `HID_PHYS`.
    pub slot: u8,
    /// From its `HID_ID`.
    pub product_id: u16,
    /// Its `HID_NAME`, which the HID++ driver replaces with the device's own name.
    pub name: String,
    pub usages: Vec<HidUsage>,
    /// Its power_supply, if the kernel made one.
    pub power: Option<PowerSupply>,
}

/// A power_supply the kernel made for a HID device (scope "Device"), as sysfs gives it.
/// The Bluetooth source reads them too, for Bluetooth HID devices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PowerSupply {
    /// `online`: whether the device is on. A receiver's child stays in sysfs while it
    /// is off.
    pub online: Option<bool>,
    /// `capacity`, in %.
    pub capacity: Option<u8>,
    /// `capacity_level`, the word some devices give instead.
    pub level: Option<String>,
    /// `model_name`.
    pub model_name: Option<String>,
    /// `status`: "Charging", "Discharging", "Full", "Not charging" or "Unknown".
    pub status: Option<String>,
}

impl PowerSupply {
    /// What its `status` says about charging; nothing for "Unknown", or no status.
    pub fn charge(&self) -> Option<Charge> {
        match self.status.as_deref().map(str::trim) {
            Some("Charging") => Some(Charge::Charging),
            Some("Full") => Some(Charge::Full),
            Some("Discharging" | "Not charging") => Some(Charge::NotCharging),
            _ => None,
        }
    }

    /// Its level: `capacity` in %, or else its `capacity_level` word. "Unknown", or
    /// nothing, gives no level.
    pub fn level(&self) -> (Option<u8>, Option<Coarse>) {
        if let Some(capacity) = self.capacity {
            return (Some(capacity.min(100)), None);
        }
        let coarse = match self.level.as_deref().map(str::trim) {
            Some("Critical") => Some(Coarse::Critical),
            Some("Low") => Some(Coarse::Low),
            Some("Normal") => Some(Coarse::Normal),
            Some("High") => Some(Coarse::High),
            Some("Full") => Some(Coarse::Full),
            _ => None,
        };
        (None, coarse)
    }
}

/// The rows of the listed devices, in listing order, each receiver followed by the
/// devices behind it that are on. Hubs, billboards and Bluetooth radios never show;
/// built-in devices only when `show_built_in` is on, though the devices behind a
/// built-in receiver still show. Ids that are still equal get `#2`, `#3`… in listing
/// order, counting hidden built-in devices too, so the setting never changes an id.
pub fn devices(infos: &[UsbInfo], show_built_in: bool) -> Vec<Device> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut rows = Vec::new();
    for info in infos.iter().filter(|info| !always_hidden(info)) {
        let id = unique(&mut seen, id(info));
        if show_built_in || info.built_in != Some(true) {
            rows.push(row(info, &id));
        }
        for child in &info.children {
            let child_id = format!("{id}/{}:{:04X}", child.slot, child.product_id);
            let child_id = unique(&mut seen, child_id);
            rows.extend(child_row(child, child_id, &id));
        }
    }
    rows
}

/// `base`, or `base#2`, `base#3`… when it was given out before.
fn unique(seen: &mut HashMap<String, usize>, base: String) -> String {
    let count = seen.entry(base.clone()).or_default();
    *count += 1;
    match *count {
        1 => base,
        n => format!("{base}#{n}"),
    }
}

/// A listed device's row. A receiver carries the kind the table knows, or else may
/// carry any kind it declares ("mouse or keyboard").
fn row(info: &UsbInfo, id: &str) -> Device {
    let product = product(info);
    let known = known_receiver(info.vendor_id, info.product_id);
    let receiver = known.is_some() || info.split || named_receiver(info.vendor_id, product);
    let kinds = match known.and_then(|(_, carries)| carries) {
        Some(kind) => vec![kind],
        None => kinds_of_usb_device(
            &info.interfaces,
            info.class,
            product,
            &info.hid_usages,
            receiver,
        ),
    };
    let name = product.map_or_else(|| fallback_name(info, &kinds), str::to_owned);
    // A battery whose device is off (`online` = 0) has no level worth showing.
    let power = info
        .battery
        .as_ref()
        .filter(|power| power.online != Some(false));
    let (battery, coarse) = power.map_or((None, None), PowerSupply::level);
    let mut device = Device::new(id, name, battery, SOURCE).usb().kinds(kinds);
    device.charge = power.and_then(PowerSupply::charge);
    if receiver {
        device = device.receiver();
    }
    if let Some(coarse) = coarse {
        device = device.coarse(coarse);
    }
    device
}

/// A device behind a receiver, with the id `<receiver id>/<slot>:<PID>`, shown only
/// while its power_supply says it is on: the kernel keeps it while it is off, and
/// without a power_supply there's no telling.
fn child_row(child: &Child, id: String, receiver_id: &str) -> Option<Device> {
    let power = child.power.as_ref()?;
    if power.online != Some(true) {
        return None;
    }
    let (battery, coarse) = power.level();
    let mut device = Device::new(id, child_name(child), battery, SOURCE)
        .usb()
        .kinds(kinds_from_hid_usages(&child.usages))
        .parent(receiver_id);
    device.charge = power.charge();
    if let Some(coarse) = coarse {
        device = device.coarse(coarse);
    }
    Some(device)
}

/// The child's `HID_NAME`. When the HID++ driver couldn't read the device's name, it
/// is left as "… PID:xxxx": then "Logitech " and the power_supply's model name (as it
/// is, if it already starts with "Logitech").
fn child_name(child: &Child) -> String {
    let name = child.name.trim();
    let model = child
        .power
        .as_ref()
        .and_then(|power| power.model_name.as_deref())
        .map(str::trim)
        .filter(|model| !model.is_empty());
    let unnamed = name.rsplit(' ').next().is_some_and(|last| {
        last.len() == 8
            && last.starts_with("PID:")
            && last[4..].bytes().all(|b| b.is_ascii_hexdigit())
    });
    match model {
        Some(model) if (unnamed || name.is_empty()) && model.starts_with("Logitech") => {
            model.to_owned()
        }
        Some(model) if unnamed || name.is_empty() => format!("Logitech {model}"),
        _ if name.is_empty() => "Wireless device".to_owned(),
        _ => name.to_owned(),
    }
}

/// Whether the product string calls the device a receiver (PLAN §4.2): one of the
/// whole words "receiver", "dongle", "transceiver", "2.4g", "unifying" or "lightspeed",
/// case ignored. "nano" and "bolt" count only from Logitech or Lenovo, whose receivers
/// use them; whole words, so "Thunderbolt" never does. Never from the interfaces
/// alone: a wired gaming mouse declares a keyboard and a mouse too.
fn named_receiver(vendor: u16, product: Option<&str>) -> bool {
    const WORDS: &[&str] = &[
        "receiver",
        "dongle",
        "transceiver",
        "2.4g",
        "unifying",
        "lightspeed",
    ];
    const MAKER_WORDS: &[&str] = &["nano", "bolt"];
    const MAKERS: &[u16] = &[0x046D, 0x17EF];
    let Some(product) = product else {
        return false;
    };
    product
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '.'))
        .map(|word| word.trim_matches('.'))
        .any(|word| {
            WORDS.contains(&word) || (MAKERS.contains(&vendor) && MAKER_WORDS.contains(&word))
        })
}

/// Never shown: hubs (USB 3 hubs are listed twice), billboard devices (the status
/// device of a USB-C display adapter) and Bluetooth radios, which the Bluetooth
/// section covers.
fn always_hidden(info: &UsbInfo) -> bool {
    const HUB: u8 = 0x09;
    const BILLBOARD: u8 = 0x11;
    const BLUETOOTH: UsbClass = UsbClass::new(0xE0, 0x01, 0x01);
    let bluetooth = if info.interfaces.is_empty() {
        info.class == BLUETOOTH
    } else {
        info.interfaces.contains(&BLUETOOTH)
    };
    info.class.class == HUB || info.class.class == BILLBOARD || bluetooth
}

/// `usb:VVVV:PPPP@<bus>-<port chain joined with '.'>`, the IDs in upper-case hex. The
/// port chain is what stays the same across re-plugging and reboots; without one, the
/// fallback location the OS gave.
fn id(info: &UsbInfo) -> String {
    let location = if info.port_chain.is_empty() {
        info.fallback_location.clone()
    } else {
        let ports: Vec<String> = info.port_chain.iter().map(u8::to_string).collect();
        format!("{}-{}", info.bus_id, ports.join("."))
    };
    format!(
        "usb:{:04X}:{:04X}@{location}",
        info.vendor_id, info.product_id
    )
}

/// The name the OS shows: the product string, trimmed; `None` when blank.
fn product(info: &UsbInfo) -> Option<&str> {
    info.product
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

/// A name for a device the OS has none for: the curated one for its VID:PID, then
/// "<vendor> <kind>", then "USB device VVVV:PPPP".
fn fallback_name(info: &UsbInfo, kinds: &[Kind]) -> String {
    if let Some((name, _)) = known_receiver(info.vendor_id, info.product_id) {
        return name.to_owned();
    }
    match (vendor(info.vendor_id), kinds.first()) {
        (Some(vendor), Some(kind)) => format!("{vendor} {}", kind.label()),
        _ => format!("USB device {:04X}:{:04X}", info.vendor_id, info.product_id),
    }
}

/// Adds a usage unless it is there already.
fn add_usage(usages: &mut Vec<HidUsage>, usage: HidUsage) {
    if !usages.contains(&usage) {
        usages.push(usage);
    }
}

/// A short, stable hash of `bytes` (FNV-1a, 32 bits) in hex: for a location the OS
/// gives as a string that may hold a serial number.
pub fn short_hash(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0x811c_9dc5_u32, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    format!("{hash:08x}")
}

fn vendor(id: u16) -> Option<&'static str> {
    VENDORS
        .binary_search_by_key(&id, |&(vendor, _)| vendor)
        .ok()
        .map(|i| VENDORS[i].1)
}

/// A receiver in the table: its name for when the OS has none, and what it carries.
fn known_receiver(vendor: u16, product: u16) -> Option<(&'static str, Option<Kind>)> {
    RECEIVERS
        .binary_search_by_key(&(vendor, product), |&(v, p, _, _)| (v, p))
        .ok()
        .map(|i| (RECEIVERS[i].2, RECEIVERS[i].3))
}

/// Wireless receivers (PLAN §4.2): the HyperX dongle, and the receivers the kernel's
/// `hid-ids.h` and `hid-logitech-dj.c` and Solaar's `base_usb.py` name (the IDs only;
/// Solaar is GPL). Each has a name for when the OS has none, and the kind it carries
/// when that is known: most receivers declare a keyboard and a mouse whatever they
/// serve. Sorted.
const RECEIVERS: &[(u16, u16, &str, Option<Kind>)] = &[
    (0x03F0, 0x0AB5, "HyperX wireless dongle", Some(Kind::Mouse)),
    (0x046D, 0xC513, "Logitech 27 MHz Receiver", None),
    (0x046D, 0xC517, "Logitech 27 MHz Receiver", None),
    (0x046D, 0xC518, "Logitech Nano Receiver", None),
    (0x046D, 0xC51A, "Logitech Nano Receiver", None),
    (0x046D, 0xC51B, "Logitech Receiver", None),
    (0x046D, 0xC521, "Logitech Nano Receiver", None),
    (0x046D, 0xC525, "Logitech Nano Receiver", None),
    (0x046D, 0xC526, "Logitech Nano Receiver", None),
    (0x046D, 0xC52B, "Logitech Unifying Receiver", None),
    (0x046D, 0xC52E, "Logitech Nano Receiver", None),
    (0x046D, 0xC52F, "Logitech Nano Receiver", Some(Kind::Mouse)),
    (0x046D, 0xC531, "Logitech Nano Receiver", None),
    (0x046D, 0xC532, "Logitech Unifying Receiver", None),
    (0x046D, 0xC534, "Logitech Nano Receiver", None),
    (0x046D, 0xC535, "Logitech Nano Receiver", None),
    (0x046D, 0xC537, "Logitech Nano Receiver", None),
    (0x046D, 0xC539, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC53A, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC53D, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC53F, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC541, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC543, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC545, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC547, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC548, "Logitech Bolt Receiver", None),
    (0x046D, 0xC54D, "Logitech Lightspeed Receiver", None),
    (0x046D, 0xC70A, "Logitech Receiver", None),
    (0x046D, 0xC70E, "Logitech Receiver", None),
    (0x046D, 0xC713, "Logitech Receiver", None),
    (0x046D, 0xC714, "Logitech Receiver", None),
    (0x046D, 0xC71B, "Logitech Receiver", None),
    (0x046D, 0xC71C, "Logitech Receiver", None),
    (0x046D, 0xC71E, "Logitech Receiver", None),
    (0x046D, 0xC71F, "Logitech Receiver", None),
    (0x17EF, 0x6042, "Lenovo Nano Receiver", None),
];

/// Short brand names by USB vendor ID, for "<vendor> <kind>" when the OS has no name
/// for a device. Sorted by ID.
const VENDORS: &[(u16, &str)] = &[
    (0x03EB, "Atmel"),
    (0x03F0, "HP"),
    (0x0403, "FTDI"),
    (0x0408, "Quanta"),
    (0x040A, "Kodak"),
    (0x0411, "Buffalo"),
    (0x041E, "Creative"),
    (0x0421, "Nokia"),
    (0x0424, "Microchip"),
    (0x043E, "LG"),
    (0x044F, "Thrustmaster"),
    (0x0458, "Genius"),
    (0x045E, "Microsoft"),
    (0x0461, "Primax"),
    (0x046A, "Cherry"),
    (0x046D, "Logitech"),
    (0x0471, "Philips"),
    (0x047F, "Plantronics"),
    (0x0480, "Toshiba"),
    (0x0483, "STMicroelectronics"),
    (0x0489, "Foxconn"),
    (0x048D, "ITE"),
    (0x0499, "Yamaha"),
    (0x04A9, "Canon"),
    (0x04B3, "IBM"),
    (0x04B4, "Cypress"),
    (0x04B8, "Epson"),
    (0x04C5, "Fujitsu"),
    (0x04CA, "Lite-On"),
    (0x04D8, "Microchip"),
    (0x04D9, "Holtek"),
    (0x04DA, "Panasonic"),
    (0x04DD, "Sharp"),
    (0x04E6, "SCM Microsystems"),
    (0x04E8, "Samsung"),
    (0x04F2, "Chicony"),
    (0x04F3, "Elan"),
    (0x04F9, "Brother"),
    (0x0502, "Acer"),
    (0x050D, "Belkin"),
    (0x054C, "Sony"),
    (0x0557, "ATEN"),
    (0x056A, "Wacom"),
    (0x056E, "Elecom"),
    (0x057E, "Nintendo"),
    (0x0582, "Roland"),
    (0x058F, "Alcor Micro"),
    (0x059F, "LaCie"),
    (0x05A9, "OmniVision"),
    (0x05AC, "Apple"),
    (0x05C6, "Qualcomm"),
    (0x05DC, "Lexar"),
    (0x05E3, "Genesys Logic"),
    (0x0603, "Novatek"),
    (0x062A, "MosArt"),
    (0x067B, "Prolific"),
    (0x0694, "LEGO"),
    (0x06CB, "Synaptics"),
    (0x06F8, "Guillemot"),
    (0x072F, "ACS"),
    (0x0738, "Mad Catz"),
    (0x076B, "OmniKey"),
    (0x0781, "SanDisk"),
    (0x07CA, "AVerMedia"),
    (0x07D1, "D-Link"),
    (0x07FD, "MOTU"),
    (0x0846, "Netgear"),
    (0x08BB, "Texas Instruments"),
    (0x08E6, "Gemalto"),
    (0x090C, "Silicon Motion"),
    (0x0930, "Toshiba"),
    (0x093A, "PixArt"),
    (0x0944, "Korg"),
    (0x0951, "Kingston"),
    (0x0955, "NVIDIA"),
    (0x096E, "Feitian"),
    (0x0A12, "CSR"),
    (0x0A5C, "Broadcom"),
    (0x0B05, "ASUS"),
    (0x0B0E, "Jabra"),
    (0x0B95, "ASIX"),
    (0x0BB4, "HTC"),
    (0x0BC2, "Seagate"),
    (0x0BDA, "Realtek"),
    (0x0C45, "Microdia"),
    (0x0CF3, "Qualcomm Atheros"),
    (0x0D28, "NXP"),
    (0x0D8C, "C-Media"),
    (0x0E0F, "VMware"),
    (0x0E8D, "MediaTek"),
    (0x0F0D, "Hori"),
    (0x0FD9, "Elgato"),
    (0x1004, "LG"),
    (0x1038, "SteelSeries"),
    (0x1050, "Yubico"),
    (0x1058, "Western Digital"),
    (0x10C4, "Silicon Labs"),
    (0x1199, "Sierra Wireless"),
    (0x1235, "Focusrite"),
    (0x12D1, "Huawei"),
    (0x1366, "SEGGER"),
    (0x138A, "Validity"),
    (0x1395, "Sennheiser"),
    (0x1397, "Behringer"),
    (0x13D3, "IMC Networks"),
    (0x13FE, "Kingston"),
    (0x148F, "Ralink"),
    (0x152D, "JMicron"),
    (0x1532, "Razer"),
    (0x154B, "PNY"),
    (0x174C, "ASMedia"),
    (0x174F, "Syntek"),
    (0x17CC, "Native Instruments"),
    (0x17EF, "Lenovo"),
    (0x18D1, "Google"),
    (0x1915, "Nordic Semiconductor"),
    (0x1949, "Amazon"),
    (0x194F, "PreSonus"),
    (0x19D2, "ZTE"),
    (0x1A86, "QinHeng"),
    (0x1B1C, "Corsair"),
    (0x1BCF, "Sunplus"),
    (0x1C4F, "SiGma Micro"),
    (0x1C75, "Arturia"),
    (0x1D6B, "Linux Foundation"),
    (0x1E7D, "ROCCAT"),
    (0x1EA7, "Sharkoon"),
    (0x2109, "VIA Labs"),
    (0x22B8, "Motorola"),
    (0x2341, "Arduino"),
    (0x2357, "TP-Link"),
    (0x239A, "Adafruit"),
    (0x24AE, "Rapoo"),
    (0x2516, "Cooler Master"),
    (0x258A, "SINO WEALTH"),
    (0x2717, "Xiaomi"),
    (0x27C6, "Goodix"),
    (0x2833, "Oculus"),
    (0x28DE, "Valve"),
    (0x2A70, "OnePlus"),
    (0x2C7C, "Quectel"),
    (0x2DC8, "8BitDo"),
    (0x2E8A, "Raspberry Pi"),
    (0x3297, "ZSA"),
    (0x32AC, "Framework"),
    (0x3434, "Keychron"),
    (0x413C, "Dell"),
    (0x8086, "Intel"),
    (0x8087, "Intel"),
    (0x80EE, "VirtualBox"),
    (0x8564, "Transcend"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Transport;

    fn usb(vendor_id: u16, product_id: u16, product: &str, chain: &[u8]) -> UsbInfo {
        UsbInfo {
            vendor_id,
            product_id,
            product: Some(product.into()),
            bus_id: "001".into(),
            port_chain: chain.to_vec(),
            fallback_location: "addr9".into(),
            ..UsbInfo::default()
        }
    }

    fn with_interfaces(mut info: UsbInfo, interfaces: &[(u8, u8, u8)]) -> UsbInfo {
        info.interfaces = interfaces
            .iter()
            .map(|&(c, s, p)| UsbClass::new(c, s, p))
            .collect();
        info
    }

    fn summary(devices: &[Device]) -> Vec<(String, String)> {
        devices
            .iter()
            .map(|d| (d.id.clone(), d.name.clone()))
            .collect()
    }

    #[test]
    fn devices_are_usb_rows_with_their_os_name_and_kinds() {
        let mouse = with_interfaces(
            usb(0x046D, 0xC08B, "  G502 HERO Gaming Mouse ", &[1, 3]),
            &[(0x03, 0x01, 0x02), (0x03, 0x00, 0x00)],
        );
        let devices = devices(&[mouse], false);
        assert_eq!(devices.len(), 1);
        let row = &devices[0];
        assert_eq!(row.id, "usb:046D:C08B@001-1.3");
        assert_eq!(row.name, "G502 HERO Gaming Mouse");
        assert_eq!(row.kinds, [Kind::Mouse]);
        assert_eq!(row.source, "usb");
        assert_eq!(row.battery, None);
        assert_eq!(row.parent, None);
        assert!(!row.receiver);
    }

    #[test]
    fn every_device_from_the_usb_source_is_usb() {
        let infos = [
            usb(0x0781, 0x5581, "Ultra", &[2]),
            usb(0x05AC, 0x12A8, "iPhone", &[3]),
            UsbInfo::default(),
        ];
        let devices = devices(&infos, true);
        assert_eq!(devices.len(), 3);
        assert!(devices.iter().all(|d| d.transport == Transport::Usb));
    }

    #[test]
    fn hubs_billboards_and_bluetooth_radios_are_hidden() {
        let mut hub = usb(0x2109, 0x2817, "USB2.0 Hub", &[1]);
        hub.class = UsbClass::new(0x09, 0x00, 0x02);
        let mut billboard = usb(0x2109, 0x0102, "USB 2.0 BILLBOARD", &[2]);
        billboard.class = UsbClass::new(0x11, 0x00, 0x00);
        let radio = with_interfaces(
            usb(0x8087, 0x0029, "Bluetooth", &[3]),
            &[(0xE0, 0x01, 0x01), (0xE0, 0x01, 0x01)],
        );
        // Windows couldn't read its interfaces: its own class says it.
        let mut radio_by_class = usb(0x0A12, 0x0001, "CSR8510 A10", &[4]);
        radio_by_class.class = UsbClass::new(0xE0, 0x01, 0x01);
        // A network adapter that is also a Bluetooth radio is a radio too.
        let combo = with_interfaces(
            usb(0x0BDA, 0xB82C, "Bluetooth Radio", &[5]),
            &[(0xE0, 0x01, 0x01), (0xFF, 0xFF, 0xFF)],
        );
        let stick = usb(0x0781, 0x5581, "Ultra", &[6]);
        let shown = devices(&[hub, billboard, radio, radio_by_class, combo, stick], true);
        assert_eq!(
            summary(&shown),
            [("usb:0781:5581@001-6".into(), "Ultra".into())]
        );
    }

    #[test]
    fn built_in_devices_show_only_when_asked() {
        let mut camera = usb(0x05AC, 0x8514, "FaceTime HD Camera", &[1]);
        camera.built_in = Some(true);
        let mut stick = usb(0x0781, 0x5581, "Ultra", &[2]);
        stick.built_in = Some(false);
        // The OS can't tell: shown.
        let unknown = usb(0x046D, 0x0825, "Webcam C270", &[3]);
        let infos = [camera, stick, unknown];
        let names =
            |show| -> Vec<String> { devices(&infos, show).into_iter().map(|d| d.name).collect() };
        assert_eq!(names(false), ["Ultra", "Webcam C270"]);
        assert_eq!(names(true), ["FaceTime HD Camera", "Ultra", "Webcam C270"]);
    }

    #[test]
    fn ids_come_from_the_port_or_the_fallback_and_stay_unique() {
        // Windows' bus id is a location path.
        let mut windows = usb(0x046D, 0xC52B, "USB Receiver", &[3, 1]);
        windows.bus_id = "PCIROOT(0)#PCI(1400)#USBROOT(0)".into();
        let no_chain = usb(0x046D, 0xC52B, "USB Receiver", &[]);
        let twin = usb(0x046D, 0xC52B, "USB Receiver", &[]);
        assert_eq!(
            devices(&[windows, no_chain, twin], false)
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>(),
            [
                "usb:046D:C52B@PCIROOT(0)#PCI(1400)#USBROOT(0)-3.1",
                "usb:046D:C52B@addr9",
                "usb:046D:C52B@addr9#2",
            ]
        );
    }

    #[test]
    fn a_device_without_a_name_gets_a_fallback() {
        let blank = |vendor, product| {
            let mut info = usb(vendor, product, "   ", &[1]);
            info.product = Some("   ".into());
            info
        };
        let receiver = blank(0x046D, 0xC52B);
        let keyboard = with_interfaces(blank(0x046D, 0xC31C), &[(0x03, 0x01, 0x01)]);
        let unknown_kind = blank(0x046D, 0x1234);
        let mut unknown_vendor = with_interfaces(blank(0xABCD, 0x0001), &[(0x08, 0x06, 0x50)]);
        unknown_vendor.product = None;
        let names: Vec<String> =
            devices(&[receiver, keyboard, unknown_kind, unknown_vendor], false)
                .into_iter()
                .map(|d| d.name)
                .collect();
        assert_eq!(
            names,
            [
                "Logitech Unifying Receiver",
                "Logitech keyboard",
                "USB device 046D:1234",
                "USB device ABCD:0001",
            ]
        );
    }

    #[test]
    fn the_names_are_the_oss_not_renamed() {
        // A known receiver keeps the name the OS gives it.
        let receiver = usb(0x046D, 0xC52B, "USB Receiver", &[1]);
        assert_eq!(devices(&[receiver], false)[0].name, "USB Receiver");
    }

    /// A Unifying receiver's interfaces: a boot keyboard, a boot mouse, HID++.
    const UNIFYING: &[(u8, u8, u8)] = &[(0x03, 0x01, 0x01), (0x03, 0x01, 0x02), (0x03, 0x00, 0x00)];

    #[test]
    fn a_receiver_may_carry_any_kind_it_declares() {
        let receiver = with_interfaces(usb(0x046D, 0xC52B, "USB Receiver", &[2]), UNIFYING);
        let row = &devices(&[receiver], false)[0];
        assert!(row.receiver);
        assert_eq!(row.name, "USB Receiver");
        assert_eq!(row.kinds, [Kind::Mouse, Kind::Keyboard]);
        assert_eq!(row.kinds_text(), "mouse or keyboard");
    }

    #[test]
    fn a_receiver_in_the_table_carries_what_the_table_says() {
        // HyperX's dongle declares a keyboard too; it serves a mouse.
        let hyperx = with_interfaces(
            usb(0x03F0, 0x0AB5, "HyperX Pulsefire Haste 2 Wireless", &[1]),
            UNIFYING,
        );
        let nano = with_interfaces(usb(0x046D, 0xC52F, "USB Receiver", &[2]), UNIFYING);
        for row in devices(&[hyperx, nano], false) {
            assert!(row.receiver, "{}", row.name);
            assert_eq!(row.kinds, [Kind::Mouse], "{}", row.name);
        }
    }

    #[test]
    fn every_receiver_in_the_plan_is_in_the_table() {
        let logitech = [
            0xC52B, 0xC532, 0xC548, 0xC52F, 0xC534, 0xC518, 0xC51A, 0xC51B, 0xC521, 0xC525, 0xC526,
            0xC52E, 0xC531, 0xC535, 0xC537, 0xC539, 0xC53A, 0xC53D, 0xC53F, 0xC541, 0xC543, 0xC545,
            0xC547, 0xC54D, 0xC513, 0xC517, 0xC70A, 0xC70E, 0xC713, 0xC714, 0xC71B, 0xC71C, 0xC71E,
            0xC71F,
        ];
        let others = [(0x17EF, 0x6042), (0x03F0, 0x0AB5)];
        let ids = logitech.map(|pid| (0x046D, pid)).into_iter().chain(others);
        for (vendor, product) in ids {
            assert!(
                known_receiver(vendor, product).is_some(),
                "{vendor:04X}:{product:04X}"
            );
        }
        assert_eq!(RECEIVERS.len(), logitech.len() + others.len());
    }

    #[test]
    fn receivers_are_named_by_whole_words() {
        let receiver = |vendor, name: &str| {
            let info = with_interfaces(usb(vendor, 0x9999, name, &[1]), UNIFYING);
            devices(&[info], false)[0].receiver
        };
        // From any maker.
        assert!(receiver(0x25A7, "2.4G Wireless Receiver"));
        assert!(receiver(0x1D57, "2.4G Mouse"));
        assert!(receiver(0x3151, "usb-dongle-123"));
        assert!(receiver(0x1915, "nRF24 Transceiver"));
        assert!(receiver(0x046D, "USB Receiver"));
        assert!(receiver(0x046D, "UNIFYING"));
        assert!(receiver(0x046D, "Lightspeed/Bolt"));
        // "nano" and "bolt" from Logitech and Lenovo only.
        assert!(receiver(0x046D, "Nano"));
        assert!(receiver(0x17EF, "Lenovo Bolt"));
        assert!(!receiver(0x2C97, "Nano S"));
        assert!(!receiver(0x2341, "Arduino Nano"));
        // Whole words only.
        assert!(!receiver(0x17EF, "ThinkPad Thunderbolt 4 Dock"));
        assert!(!receiver(0x046D, "Thunderbolt 4 Dock"));
        assert!(!receiver(0x1A2C, "Receivers Hub Mouse"));
        assert!(!receiver(0x1A2C, "2.4GHz Mouse"));
        // Never from the interfaces alone: a wired gaming mouse declares the same.
        assert!(!receiver(0x046D, "G502 HERO Gaming Mouse"));
    }

    #[test]
    fn a_device_the_kernel_split_is_a_receiver() {
        let mut split = with_interfaces(usb(0x1234, 0x5678, "Wireless Device", &[1]), UNIFYING);
        split.split = true;
        let row = &devices(&[split], false)[0];
        assert!(row.receiver);
        assert_eq!(row.kinds_text(), "mouse or keyboard");
    }

    #[test]
    fn the_kernels_status_says_whether_it_charges() {
        let charge = |status: Option<&str>| {
            PowerSupply {
                status: status.map(str::to_owned),
                ..PowerSupply::default()
            }
            .charge()
        };
        assert_eq!(charge(Some("Charging")), Some(Charge::Charging));
        assert_eq!(charge(Some("Full")), Some(Charge::Full));
        assert_eq!(charge(Some("Discharging")), Some(Charge::NotCharging));
        assert_eq!(charge(Some("Not charging")), Some(Charge::NotCharging));
        assert_eq!(charge(Some("Unknown")), None);
        assert_eq!(charge(None), None);
    }

    #[test]
    fn a_battery_brings_its_charge_unless_its_device_is_off() {
        let charging = |online| PowerSupply {
            online,
            capacity: Some(40),
            status: Some("Charging".into()),
            ..PowerSupply::default()
        };
        let mut own = usb(0x054C, 0x0CE6, "DualSense Wireless Controller", &[3]);
        own.battery = Some(charging(None));
        let child = child(
            1,
            0x4082,
            "Logitech MX Master 3",
            Some(charging(Some(true))),
        );
        let mut receiver = usb(0x046D, 0xC52B, "USB Receiver", &[3]);
        receiver.children = vec![child];
        let rows = devices(&[own.clone(), receiver], false);
        let charges: Vec<_> = rows.iter().map(|d| (d.name.as_str(), d.charge)).collect();
        assert_eq!(
            charges,
            [
                ("DualSense Wireless Controller", Some(Charge::Charging)),
                ("USB Receiver", None),
                ("Logitech MX Master 3", Some(Charge::Charging)),
            ]
        );
        own.battery = Some(charging(Some(false)));
        assert_eq!(devices(&[own], false)[0].charge, None);
    }

    fn power(online: Option<bool>, capacity: Option<u8>, level: Option<&str>) -> PowerSupply {
        PowerSupply {
            status: None,
            online,
            capacity,
            level: level.map(str::to_owned),
            model_name: None,
        }
    }

    fn child(slot: u8, product_id: u16, name: &str, power: Option<PowerSupply>) -> Child {
        Child {
            slot,
            product_id,
            name: name.into(),
            usages: vec![HidUsage::new(0x01, 0x02)],
            power,
        }
    }

    #[test]
    fn the_devices_behind_a_receiver_show_under_it_while_on() {
        let mut receiver = with_interfaces(usb(0x046D, 0xC52B, "USB Receiver", &[2]), UNIFYING);
        receiver.split = true;
        let mut keyboard = child(
            2,
            0x4023,
            "Logitech K400",
            Some(power(Some(true), None, None)),
        );
        keyboard.usages = vec![HidUsage::new(0x01, 0x06), HidUsage::new(0x0C, 0x01)];
        receiver.children = vec![
            child(
                1,
                0x4082,
                "Logitech MX Master 3",
                Some(power(Some(true), Some(80), None)),
            ),
            keyboard,
            // Off: the kernel keeps it.
            child(
                3,
                0x405E,
                "Logitech M720",
                Some(power(Some(false), Some(50), None)),
            ),
            // No power_supply: no telling.
            child(4, 0x4051, "Logitech M510", None),
        ];
        let rows = devices(&[receiver], false);
        assert_eq!(
            summary(&rows),
            [
                ("usb:046D:C52B@001-2".into(), "USB Receiver".into()),
                (
                    "usb:046D:C52B@001-2/1:4082".into(),
                    "Logitech MX Master 3".into()
                ),
                ("usb:046D:C52B@001-2/2:4023".into(), "Logitech K400".into()),
            ]
        );
        let (mouse, keyboard) = (&rows[1], &rows[2]);
        assert_eq!(mouse.parent.as_deref(), Some("usb:046D:C52B@001-2"));
        assert_eq!(mouse.kinds, [Kind::Mouse]);
        assert_eq!(mouse.battery, Some(80));
        assert!(!mouse.receiver);
        assert_eq!(mouse.transport, Transport::Usb);
        assert_eq!(keyboard.kinds, [Kind::Keyboard]);
        assert_eq!(keyboard.battery, None);
    }

    #[test]
    fn a_child_without_its_name_is_named_from_its_model() {
        let mut supply = power(Some(true), None, None);
        supply.model_name = Some("MX Anywhere 3".into());
        let unnamed = child(
            1,
            0x4090,
            "Logitech Wireless Device PID:4090",
            Some(supply.clone()),
        );
        assert_eq!(child_name(&unnamed), "Logitech MX Anywhere 3");
        // The kernel's own name wins.
        let named = child(1, 0x4090, "Logitech MX Anywhere 3S", Some(supply));
        assert_eq!(child_name(&named), "Logitech MX Anywhere 3S");
        // No model name: the kernel's name as it is.
        let bare = child(1, 0x4090, "Logitech Wireless Device PID:4090", None);
        assert_eq!(child_name(&bare), "Logitech Wireless Device PID:4090");
        // "PID:" followed by something else isn't the placeholder.
        let mut odd = power(Some(true), None, None);
        odd.model_name = Some("Pebble".into());
        let pid_word = child(1, 0x4090, "Mouse PID:XYZW", Some(odd));
        assert_eq!(child_name(&pid_word), "Mouse PID:XYZW");
        // A model name with the brand in it isn't doubled.
        let mut branded = power(Some(true), None, None);
        branded.model_name = Some("Logitech Pebble".into());
        let unnamed = child(
            1,
            0x4090,
            "Logitech Wireless Device PID:4090",
            Some(branded),
        );
        assert_eq!(child_name(&unnamed), "Logitech Pebble");
        // Nothing at all.
        assert_eq!(child_name(&child(1, 0x4090, " ", None)), "Wireless device");
    }

    #[test]
    fn twin_children_get_unique_ids() {
        let on = || Some(power(Some(true), Some(50), None));
        let mut receiver = usb(0x046D, 0xC52B, "USB Receiver", &[2]);
        receiver.children = vec![
            child(1, 0x4082, "Mouse", on()),
            child(1, 0x4082, "Mouse", on()),
        ];
        let ids: Vec<String> = devices(&[receiver], false)
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(
            ids,
            [
                "usb:046D:C52B@001-2",
                "usb:046D:C52B@001-2/1:4082",
                "usb:046D:C52B@001-2/1:4082#2"
            ]
        );
    }

    #[test]
    fn levels_come_from_capacity_or_the_level_word() {
        let cases: &[(PowerSupply, Option<u8>, Option<Coarse>)] = &[
            (power(Some(true), Some(42), Some("Low")), Some(42), None),
            (power(Some(true), Some(250), None), Some(100), None),
            (
                power(Some(true), None, Some("Critical")),
                None,
                Some(Coarse::Critical),
            ),
            (
                power(Some(true), None, Some("Low")),
                None,
                Some(Coarse::Low),
            ),
            (
                power(Some(true), None, Some("Normal")),
                None,
                Some(Coarse::Normal),
            ),
            (
                power(Some(true), None, Some("High")),
                None,
                Some(Coarse::High),
            ),
            (
                power(Some(true), None, Some("Full")),
                None,
                Some(Coarse::Full),
            ),
            (power(Some(true), None, Some("Unknown")), None, None),
            (power(Some(true), None, None), None, None),
        ];
        for (supply, battery, coarse) in cases {
            assert_eq!(supply.level(), (*battery, *coarse), "{supply:?}");
            let mut receiver = usb(0x046D, 0xC52B, "USB Receiver", &[2]);
            receiver.children = vec![child(1, 0x4082, "Mouse", Some(supply.clone()))];
            let mouse = &devices(&[receiver], false)[1];
            assert_eq!((mouse.battery, mouse.coarse), (*battery, *coarse));
        }
    }

    #[test]
    fn a_device_reporting_its_own_battery_has_it_on_its_row() {
        let mut headset = with_interfaces(
            usb(0x1038, 0x12AD, "SteelSeries Arctis 7", &[1]),
            &[(0x01, 0x01, 0x00), (0x01, 0x02, 0x00), (0x03, 0x00, 0x00)],
        );
        headset.battery = Some(power(None, Some(65), None));
        let row = &devices(std::slice::from_ref(&headset), false)[0];
        assert_eq!(row.battery, Some(65));
        assert!(!row.receiver);
        // The headset is off: the dongle stays, without a level.
        headset.battery = Some(power(Some(false), Some(65), Some("Normal")));
        let row = &devices(&[headset], false)[0];
        assert_eq!((row.battery, row.coarse), (None, None));
    }

    #[test]
    fn a_hidden_built_in_receiver_keeps_the_devices_behind_it() {
        let mut receiver = usb(0x046D, 0xC52B, "USB Receiver", &[2]);
        receiver.built_in = Some(true);
        receiver.children = vec![child(
            1,
            0x4082,
            "Mouse",
            Some(power(Some(true), Some(9), None)),
        )];
        let rows = devices(std::slice::from_ref(&receiver), false);
        assert_eq!(
            summary(&rows),
            [("usb:046D:C52B@001-2/1:4082".into(), "Mouse".into())]
        );
        assert_eq!(devices(&[receiver], true).len(), 2);
    }

    #[test]
    fn hidden_built_in_devices_still_count_for_ids() {
        // Twins without a port chain: the setting doesn't move the visible one's id.
        let mut built_in = usb(0x046D, 0xC52B, "USB Receiver", &[]);
        built_in.built_in = Some(true);
        let external = usb(0x046D, 0xC52B, "USB Receiver", &[]);
        let infos = [built_in, external];
        let last_id = |show| devices(&infos, show).last().map(|d| d.id.clone());
        assert_eq!(last_id(false), last_id(true));
        assert_eq!(last_id(false).as_deref(), Some("usb:046D:C52B@addr9#2"));
    }

    #[test]
    fn hid_usages_decide_kinds_the_interfaces_dont() {
        let mut pad = with_interfaces(
            usb(0x054C, 0x0CE6, "Wireless Controller", &[1]),
            &[(0x01, 0x01, 0x00), (0x01, 0x02, 0x00), (0x03, 0x00, 0x00)],
        );
        pad.hid_usages = vec![HidUsage::new(0x01, 0x05)];
        assert_eq!(
            devices(&[pad], false)[0].kinds,
            [Kind::Gamepad, Kind::Audio]
        );
    }

    #[test]
    fn the_tables_are_sorted_and_unique() {
        assert!(VENDORS.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(
            RECEIVERS
                .windows(2)
                .all(|w| (w[0].0, w[0].1) < (w[1].0, w[1].1))
        );
        assert!(VENDORS.len() >= 100);
        assert_eq!(vendor(0x046D), Some("Logitech"));
        assert_eq!(vendor(0x0000), None);
    }

    #[test]
    fn the_short_hash_is_stable() {
        // FNV-1a test vectors.
        assert_eq!(short_hash(b""), "811c9dc5");
        assert_eq!(short_hash(b"a"), "e40c292c");
        assert_eq!(short_hash(b"foobar"), "bf9cf968");
    }
}
