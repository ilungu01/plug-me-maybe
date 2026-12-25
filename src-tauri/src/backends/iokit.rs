//! IOKit helpers (macOS): every IORegistry service with a given property, whatever
//! its class, with the properties the sources read from it or its parents; and one
//! USB device's own name and port type.

use std::ffi::c_void;

use core_foundation::base::{CFType, TCFType, kCFAllocatorDefault};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use io_kit_sys::keys::kIOServicePlane;
use io_kit_sys::ret::kIOReturnSuccess;
use io_kit_sys::types::{io_iterator_t, io_object_t, io_registry_entry_t};
use io_kit_sys::{
    IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty,
    IORegistryEntryGetParentEntry, IORegistryEntryIDMatching, IORegistryEntrySearchCFProperty,
    IOServiceGetMatchingService, IOServiceGetMatchingServices, kIORegistryIterateParents,
    kIORegistryIterateRecursively,
};

use crate::backends::macos::IoService;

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
    fn a_missing_usb_device_has_no_entry() {
        // No registry entry has ID 0. Read-only: nothing is opened.
        assert!(usb_entry(0).is_none());
    }
}
