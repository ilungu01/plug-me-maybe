//! macOS: whether a USB device is built in, the device's own name, and its HID usages
//! (PLAN §4.1, §4.2).
//!
//! - **Built in.** Each USB port has a type: standard, captive (a device is wired to
//!   it), internal, and others. The port's `port-status` holds it (low four bits); the
//!   device's `USBPortType` says the same. The internal devices of a Mac with a T2 chip
//!   (keyboard, trackpad, camera) hang off the chip's virtual controller (VHCI).
//! - **The name.** nusb looks the product string up through the device's parents too,
//!   so a device without one would show its hub's name. Only the device's own counts.
//! - **HID usages.** Each HID device macOS made for a USB interface keeps its
//!   top-level usages (`DeviceUsagePairs`); they go to the USB device above it. Built-in
//!   ones and those on other transports are left out.

/// `kIOUSBHostPortTypeCaptive` and `kIOUSBHostPortTypeInternal`.
const CAPTIVE: i64 = 1;
const INTERNAL: i64 = 2;

/// Whether a device is built in, from the type of its port, its depth (1: right on a
/// port of the Mac's own controller) and whether its bus is the T2's virtual one:
/// - on the virtual bus, or on an internal port: built in;
/// - on a captive port of the Mac's own controller: built in; a captive port on a hub
///   belongs to a display or a dock, so that device is external;
/// - any other port type: external. No port type: unknown, shown.
fn verdict(port_type: Option<i64>, depth: usize, virtual_bus: bool) -> Option<bool> {
    if virtual_bus {
        return Some(true);
    }
    let port_type = port_type?;
    Some(port_type == INTERNAL || (port_type == CAPTIVE && depth == 1))
}

#[cfg(target_os = "macos")]
pub use ffi::Extras;

#[cfg(target_os = "macos")]
mod ffi {
    use std::collections::{HashMap, HashSet};

    use nusb::{DeviceInfo, MaybeFuture, UsbControllerType};

    use super::super::{UsbInfo, add_usage};
    use super::verdict;
    use crate::backends::iokit;
    use crate::backends::kind::HidUsage;

    /// What one listing needs besides nusb's devices: the virtual buses, and the HID
    /// usages by USB device.
    pub struct Extras {
        virtual_buses: HashSet<String>,
        usages: HashMap<u64, Vec<HidUsage>>,
    }

    impl Extras {
        pub fn new(_listed: &[DeviceInfo]) -> Self {
            let virtual_buses = nusb::list_buses()
                .wait()
                .map(|buses| {
                    buses
                        .filter(|bus| bus.controller_type() == Some(UsbControllerType::VHCI))
                        .map(|bus| bus.bus_id().to_owned())
                        .collect()
                })
                .unwrap_or_default();
            let mut usages: HashMap<u64, Vec<HidUsage>> = HashMap::new();
            match iokit::usb_hid_usages() {
                Ok(found) => {
                    for (device, page, usage) in found {
                        add_usage(
                            usages.entry(device).or_default(),
                            HidUsage::new(page, usage),
                        );
                    }
                }
                Err(e) => {
                    crate::backends::note_once("usb", &format!("couldn't read HID usages ({e})"));
                }
            }
            Self {
                virtual_buses,
                usages,
            }
        }

        /// The device's own name, whether it is built in, and its HID usages. A device
        /// unplugged since the listing keeps nusb's name and shows.
        pub fn apply(&self, device: &DeviceInfo, info: &mut UsbInfo) {
            let virtual_bus = self.virtual_buses.contains(device.bus_id());
            let port_type = match iokit::usb_entry(device.registry_entry_id()) {
                Some(entry) => {
                    info.product = entry.product;
                    entry.port_type
                }
                None => None,
            };
            info.built_in = verdict(port_type, device.port_chain().len(), virtual_bus);
            if let Some(usages) = self.usages.get(&device.registry_entry_id()) {
                info.hid_usages.clone_from(usages);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STANDARD: i64 = 0;

    #[test]
    fn internal_ports_and_the_t2_bus_are_built_in() {
        assert_eq!(verdict(Some(INTERNAL), 1, false), Some(true));
        assert_eq!(verdict(Some(INTERNAL), 2, false), Some(true));
        assert_eq!(verdict(None, 1, true), Some(true));
        assert_eq!(verdict(Some(STANDARD), 2, true), Some(true));
    }

    #[test]
    fn a_captive_port_is_built_in_only_on_the_macs_own_controller() {
        assert_eq!(verdict(Some(CAPTIVE), 1, false), Some(true));
        // A display's webcam, wired to the display's hub.
        assert_eq!(verdict(Some(CAPTIVE), 2, false), Some(false));
    }

    #[test]
    fn other_ports_are_external_and_no_answer_shows_it() {
        assert_eq!(verdict(Some(STANDARD), 1, false), Some(false));
        // The USB-C ports of an Apple silicon Mac report 5.
        assert_eq!(verdict(Some(5), 1, false), Some(false));
        assert_eq!(verdict(None, 1, false), None);
    }
}
