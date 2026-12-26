//! IOKit helpers (macOS): every IORegistry service with a given property, whatever
//! its class, with the properties the sources read from it or its parents; one USB
//! device's own name and port type; the HID usages of the USB devices; and the HID
//! devices on Bluetooth. Only named properties are read, never a whole property table,
//! and no device is opened.

use std::ffi::c_void;

use core_foundation::array::CFArray;
use core_foundation::base::{CFType, TCFType, kCFAllocatorDefault};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use io_kit_sys::keys::kIOServicePlane;
use io_kit_sys::ret::kIOReturnSuccess;
use io_kit_sys::types::{io_iterator_t, io_object_t, io_registry_entry_t};
use io_kit_sys::{
    IOIteratorNext, IOObjectConformsTo, IOObjectRelease, IORegistryEntryCreateCFProperty,
    IORegistryEntryGetParentEntry, IORegistryEntryGetRegistryEntryID, IORegistryEntryIDMatching,
    IORegistryEntrySearchCFProperty, IOServiceGetMatchingService, IOServiceGetMatchingServices,
    IOServiceMatching, kIORegistryIterateParents, kIORegistryIterateRecursively,
};

use crate::backends::kind::HidUsage;
use crate::backends::macos::{BluetoothHid, IoService};

/// `kIOMainPortDefault`, which is defined as `MACH_PORT_NULL`.
const MAIN_PORT_DEFAULT: u32 = 0;

/// Releases an IOKit object (iterator or registry entry) on drop.
struct IoObject(io_object_t);

impl Drop for IoObject {
    fn drop(&mut self) {
        // SAFETY: we own one reference to this object.
        unsafe { IOObjectRelease(self.0) };
    }
}

pub fn battery_services() -> anyhow::Result<Vec<IoService>> {
    services_with("BatteryPercent")
}

/// Every IOService that has `property`, with the properties we read. Matched
/// by `IOPropertyExistsMatch`, so the class doesn't matter.
pub fn services_with(property: &str) -> anyhow::Result<Vec<IoService>> {
    let matching = CFDictionary::from_CFType_pairs(&[(
        CFString::from_static_string("IOPropertyExistsMatch").as_CFType(),
        CFString::new(property).as_CFType(),
    )]);
    // IOServiceGetMatchingServices always consumes one reference to the
    // dictionary, so ours is handed over rather than released.
    let matching_ref = matching.as_concrete_TypeRef();
    std::mem::forget(matching);
    let mut iterator: io_iterator_t = 0;
    // SAFETY: a valid dictionary reference (consumed) and a valid out-param.
    let result =
        unsafe { IOServiceGetMatchingServices(MAIN_PORT_DEFAULT, matching_ref, &mut iterator) };
    anyhow::ensure!(
        result == kIOReturnSuccess,
        "IOServiceGetMatchingServices failed: 0x{result:08X}"
    );
    let iterator = IoObject(iterator);

    let mut services = Vec::new();
    loop {
        // SAFETY: a valid iterator; each returned entry is ours to release.
        let entry = unsafe { IOIteratorNext(iterator.0) };
        if entry == 0 {
            break;
        }
        let entry = IoObject(entry);
        services.push(IoService {
            product: search(&entry, "Product").and_then(string),
            battery_percent: property_of(&entry, "BatteryPercent").and_then(number),
            address: search(&entry, "DeviceAddress").and_then(string),
        });
    }
    Ok(services)
}

/// What the IORegistry says about one USB device, from the device and its port only:
/// unlike nusb's reads, never inherited from the hub above it.
pub struct UsbEntry {
    /// The device's own product string.
    pub product: Option<String>,
    /// The type of the port it is plugged into: `port-status & 0xF` of that port, or
    /// else the device's own `USBPortType`.
    pub port_type: Option<i64>,
}

/// The USB device with this registry entry ID (nusb's `registry_entry_id`), if it is
/// still there.
pub fn usb_entry(registry_id: u64) -> Option<UsbEntry> {
    // SAFETY: plain value in; a +1 dictionary or null out.
    let matching = unsafe { IORegistryEntryIDMatching(registry_id) };
    if matching.is_null() {
        return None;
    }
    // SAFETY: a valid dictionary, which the call consumes; 0 when nothing matches.
    let device = unsafe { IOServiceGetMatchingService(MAIN_PORT_DEFAULT, matching) };
    if device == 0 {
        return None;
    }
    let device = IoObject(device);
    let product = property_of(&device, "kUSBProductString")
        .or_else(|| property_of(&device, "USB Product Name"))
        .and_then(string);
    let port_status = parent_of(&device)
        .and_then(|port| property_of(&port, "port-status"))
        .and_then(number);
    let port_type = port_status
        .map(|status| status & 0xF)
        .or_else(|| property_of(&device, "USBPortType").and_then(number));
    Some(UsbEntry { product, port_type })
}

/// The top-level usages of every HID device on USB that isn't built in, each with the
/// registry entry ID of the USB device it belongs to (nusb's `registry_entry_id`).
/// Nothing is opened: these are the properties macOS keeps for each HID device.
pub fn usb_hid_usages() -> anyhow::Result<Vec<(u64, u16, u16)>> {
    let mut found = Vec::new();
    each_external_hid_device(|entry, transport| {
        if transport != "USB" {
            return;
        }
        let Some(device) = usb_device_above(entry) else {
            return;
        };
        found.extend(
            usage_pairs(entry)
                .into_iter()
                .map(|(page, usage)| (device, page, usage)),
        );
    })?;
    Ok(found)
}

/// Every HID device on Bluetooth (classic or LE) that isn't built in, with its own
/// name, its address (from it or its parents) and its top-level usages. A HID device
/// exists only while its device is connected.
pub fn bluetooth_hid_devices() -> anyhow::Result<Vec<BluetoothHid>> {
    let mut found = Vec::new();
    each_external_hid_device(|entry, transport| {
        if !matches!(transport, "Bluetooth" | "BluetoothLowEnergy") {
            return;
        }
        found.push(BluetoothHid {
            // Its own name only: a parent's would be the Bluetooth controller's.
            product: property_of(entry, "Product").and_then(string),
            address: search(entry, "DeviceAddress").and_then(string),
            usages: usage_pairs(entry)
                .into_iter()
                .map(|(page, usage)| HidUsage::new(page, usage))
                .collect(),
        });
    })?;
    Ok(found)
}

/// Calls `visit` with every HID device that isn't built in, and its `Transport`.
fn each_external_hid_device(mut visit: impl FnMut(&IoObject, &str)) -> anyhow::Result<()> {
    // SAFETY: a NUL-terminated class name; the result is +1 or null.
    let matching = unsafe { IOServiceMatching(c"IOHIDDevice".as_ptr()) };
    anyhow::ensure!(!matching.is_null(), "IOServiceMatching failed");
    let mut iterator: io_iterator_t = 0;
    // SAFETY: a valid dictionary, which the call consumes, and a valid out-param.
    let result = unsafe {
        IOServiceGetMatchingServices(MAIN_PORT_DEFAULT, matching.cast_const(), &mut iterator)
    };
    anyhow::ensure!(
        result == kIOReturnSuccess,
        "IOServiceGetMatchingServices failed: 0x{result:08X}"
    );
    let iterator = IoObject(iterator);
    loop {
        // SAFETY: a valid iterator; each returned entry is ours to release.
        let entry = unsafe { IOIteratorNext(iterator.0) };
        if entry == 0 {
            break;
        }
        let entry = IoObject(entry);
        if property_of(&entry, "Built-In").and_then(boolean) == Some(true) {
            continue;
        }
        if let Some(transport) = property_of(&entry, "Transport").and_then(string) {
            visit(&entry, &transport);
        }
    }
    Ok(())
}

/// The registry entry ID of the USB device a HID device belongs to: on a composite
/// device, two levels up (the interface, then the device).
fn usb_device_above(entry: &IoObject) -> Option<u64> {
    let mut current = parent_of(entry)?;
    for _ in 0..4 {
        // SAFETY: a valid entry and NUL-terminated class names.
        let usb = unsafe {
            IOObjectConformsTo(current.0, c"IOUSBHostDevice".as_ptr()) != 0
                || IOObjectConformsTo(current.0, c"IOUSBDevice".as_ptr()) != 0
        };
        if usb {
            let mut id = 0u64;
            // SAFETY: a valid entry and out-param.
            let result = unsafe { IORegistryEntryGetRegistryEntryID(current.0, &mut id) };
            return (result == kIOReturnSuccess).then_some(id);
        }
        current = parent_of(&current)?;
    }
    None
}

/// A HID device's top-level usages: `DeviceUsagePairs`, or else its primary usage.
fn usage_pairs(entry: &IoObject) -> Vec<(u16, u16)> {
    let pairs: Vec<(u16, u16)> = property_of(entry, "DeviceUsagePairs")
        .and_then(|value| value.downcast::<CFArray>())
        .map(|array| {
            array
                .iter()
                .filter(|item| !item.is_null())
                .filter_map(|item| {
                    // SAFETY: a non-null CF object the array keeps alive; retained here.
                    let pair = unsafe { CFType::wrap_under_get_rule(*item) };
                    let pair = pair.downcast::<CFDictionary>()?;
                    let page = entry_number(&pair, "DeviceUsagePage")?;
                    let usage = entry_number(&pair, "DeviceUsage")?;
                    Some((page, usage))
                })
                .collect()
        })
        .unwrap_or_default();
    if !pairs.is_empty() {
        return pairs;
    }
    let primary = |key| {
        property_of(entry, key)
            .and_then(number)
            .and_then(|n| u16::try_from(n).ok())
    };
    match (primary("PrimaryUsagePage"), primary("PrimaryUsage")) {
        (Some(page), Some(usage)) => vec![(page, usage)],
        _ => Vec::new(),
    }
}

/// A 16-bit number in a CF dictionary.
fn entry_number(dictionary: &CFDictionary, key: &'static str) -> Option<u16> {
    let key = CFString::from_static_string(key);
    let value = dictionary.find(key.as_CFTypeRef())?;
    if value.is_null() {
        return None;
    }
    // SAFETY: a non-null CF object the dictionary keeps alive; retained here.
    let value = unsafe { CFType::wrap_under_get_rule(*value) };
    number(value).and_then(|n| u16::try_from(n).ok())
}

/// The entry's first parent in the service plane: for a USB device, its port.
fn parent_of(entry: &IoObject) -> Option<IoObject> {
    let mut parent: io_registry_entry_t = 0;
    // SAFETY: valid entry, plane name and out-param; on success the parent is ours to
    // release.
    let result = unsafe { IORegistryEntryGetParentEntry(entry.0, kIOServicePlane, &mut parent) };
    (result == kIOReturnSuccess && parent != 0).then(|| IoObject(parent))
}

/// A property of the entry itself.
fn property_of(entry: &IoObject, key: &str) -> Option<CFType> {
    let key = CFString::new(key);
    // SAFETY: valid entry and key; the result follows the Create rule.
    let value = unsafe {
        IORegistryEntryCreateCFProperty(entry.0, key.as_concrete_TypeRef(), kCFAllocatorDefault, 0)
    };
    wrap(value)
}

/// A property of the entry or, failing that, of its parents.
fn search(entry: &IoObject, key: &str) -> Option<CFType> {
    let key = CFString::new(key);
    // SAFETY: valid entry, plane name and key; the result follows the Create rule.
    let value = unsafe {
        IORegistryEntrySearchCFProperty(
            entry.0,
            kIOServicePlane,
            key.as_concrete_TypeRef(),
            kCFAllocatorDefault,
            kIORegistryIterateRecursively | kIORegistryIterateParents,
        )
    };
    wrap(value)
}

/// Takes ownership of a +1 CF reference (released on drop), if any.
fn wrap(value: *const c_void) -> Option<CFType> {
    // SAFETY: non-null values come from a Create-rule function.
    (!value.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(value) })
}

fn string(value: CFType) -> Option<String> {
    value.downcast::<CFString>().map(|s| s.to_string())
}

fn number(value: CFType) -> Option<i64> {
    value.downcast::<CFNumber>().and_then(|n| n.to_i64())
}

fn boolean(value: CFType) -> Option<bool> {
    value.downcast::<CFBoolean>().map(bool::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iokit_matching_works() {
        // Every Mac has services with a `Product` (keyboards, trackpads,
        // hubs…); this exercises matching, iteration, property reads and
        // releases without depending on a battery device being connected.
        let services = services_with("Product").expect("IOKit query");
        assert!(
            services
                .iter()
                .all(|s| s.battery_percent.is_none_or(|b| b >= 0))
        );
        battery_services().expect("IOKit query");
    }

    #[test]
    fn hid_usages_read_without_opening_anything() {
        // Read-only, like the listing: whatever is plugged in, the query works and
        // every usage belongs to a USB device.
        let usages = usb_hid_usages().expect("IOKit query");
        assert!(usages.iter().all(|&(device, _, _)| device != 0));
    }

    #[test]
    fn bluetooth_hid_devices_read_without_opening_anything() {
        // Read-only, like the listing; whatever is connected, the query works. Nothing
        // about the devices is printed.
        let devices = bluetooth_hid_devices().expect("IOKit query");
        assert!(devices.iter().all(|d| d.usages.len() < 1000));
    }

    #[test]
    fn a_missing_usb_device_has_no_entry() {
        // No registry entry has ID 0. Read-only: nothing is opened.
        assert!(usb_entry(0).is_none());
    }
}
