//! USB devices (PLAN §4.1).
//!
//! - `list`: the USB source. nusb's listing on every read and its plug/unplug watch,
//!   on every OS, with each OS's extras: whether a device is built in (`linux.rs`,
//!   `windows.rs`, `macos.rs`) and, on macOS, the device's own name.
//! - This file is pure: what the listing found ([`UsbInfo`]) becomes rows. It has the
//!   hide rules, the built-in filter, names, kinds and ids, and the curated name tables.
//! - `hedgehog`: on Windows, the HyperX mouse behind its dongle, a source of its own.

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

use super::kind::{UsbClass, kinds_from_usb_interfaces};
use crate::model::{Device, Kind};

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
}

/// The rows of the listed devices, in listing order. Hubs, billboards and Bluetooth
/// radios never show; built-in devices only when `show_built_in` is on. Ids that are
/// still equal get `#2`, `#3`… in listing order.
pub fn devices(infos: &[UsbInfo], show_built_in: bool) -> Vec<Device> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    infos
        .iter()
        .filter(|info| !always_hidden(info))
        .filter(|info| show_built_in || info.built_in != Some(true))
        .map(|info| {
            let base = id(info);
            let count = seen.entry(base.clone()).or_default();
            *count += 1;
            let id = match *count {
                1 => base,
                n => format!("{base}#{n}"),
            };
            let product = product(info);
            let kinds = kinds_from_usb_interfaces(&info.interfaces, info.class, product);
            let name = product.map_or_else(|| fallback_name(info, &kinds), str::to_owned);
            Device::new(id, name, None, SOURCE).usb().kinds(kinds)
        })
        .collect()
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
    if let Some(name) = receiver_name(info.vendor_id, info.product_id) {
        return name.to_owned();
    }
    match (vendor(info.vendor_id), kinds.first()) {
        (Some(vendor), Some(kind)) => format!("{vendor} {}", kind.label()),
        _ => format!("USB device {:04X}:{:04X}", info.vendor_id, info.product_id),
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

fn receiver_name(vendor: u16, product: u16) -> Option<&'static str> {
    RECEIVERS
        .iter()
        .find(|&&(v, p, _)| (v, p) == (vendor, product))
        .map(|&(_, _, name)| name)
}

/// Wireless receivers, with a name for when the OS has none: the HyperX dongle, and
/// the receivers the kernel's `hid-logitech-dj.c` and Solaar's receiver list name (the
/// IDs only). Phase 7 also marks them as receivers (PLAN §4.2). Sorted.
const RECEIVERS: &[(u16, u16, &str)] = &[
    (0x03F0, 0x0AB5, "HyperX wireless dongle"),
    (0x046D, 0xC513, "Logitech 27 MHz Receiver"),
    (0x046D, 0xC517, "Logitech 27 MHz Receiver"),
    (0x046D, 0xC518, "Logitech Nano Receiver"),
    (0x046D, 0xC51A, "Logitech Nano Receiver"),
    (0x046D, 0xC51B, "Logitech Receiver"),
    (0x046D, 0xC521, "Logitech Nano Receiver"),
    (0x046D, 0xC525, "Logitech Nano Receiver"),
    (0x046D, 0xC526, "Logitech Nano Receiver"),
    (0x046D, 0xC52B, "Logitech Unifying Receiver"),
    (0x046D, 0xC52E, "Logitech Nano Receiver"),
    (0x046D, 0xC52F, "Logitech Nano Receiver"),
    (0x046D, 0xC531, "Logitech Nano Receiver"),
    (0x046D, 0xC532, "Logitech Unifying Receiver"),
    (0x046D, 0xC534, "Logitech Nano Receiver"),
    (0x046D, 0xC535, "Logitech Nano Receiver"),
    (0x046D, 0xC537, "Logitech Nano Receiver"),
    (0x046D, 0xC539, "Logitech Lightspeed Receiver"),
    (0x046D, 0xC53A, "Logitech Lightspeed Receiver"),
    (0x046D, 0xC53D, "Logitech Lightspeed Receiver"),
    (0x046D, 0xC53F, "Logitech Lightspeed Receiver"),
    (0x046D, 0xC541, "Logitech Lightspeed Receiver"),
    (0x046D, 0xC545, "Logitech Lightspeed Receiver"),
    (0x046D, 0xC547, "Logitech Lightspeed Receiver"),
    (0x046D, 0xC548, "Logitech Bolt Receiver"),
    (0x17EF, 0x6042, "Lenovo Nano Receiver"),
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
