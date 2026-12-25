//! macOS: IOKit every read, plus a rate-limited `system_profiler` for AirPods-style
//! devices.
//!
//! - **IOKit (cheap, every read):** every IORegistry service that has a
//!   `BatteryPercent` property, whatever its class (Apple's class names change
//!   between macOS versions). It reads `Product` and `DeviceAddress` from the
//!   service or its parents. This covers Magic Mouse, Keyboard, Trackpad and many
//!   other HID devices.
//! - **`system_profiler SPBluetoothDataType -json` (expensive):** connected devices
//!   with `device_batteryLevel*` keys: AirPods and Beats Left/Right/Case, and the
//!   main level of other headphones and devices IOKit doesn't cover. It runs at most
//!   every 10 minutes, on *Refresh now*, and only while Settings allows it. Results
//!   are cached between runs.
//!
//! The two are merged by Bluetooth address; IOKit wins for the main level.
//!
//! The parsing below is pure and compiled on every OS so it is tested everywhere;
//! only the IOKit and process code at the bottom is macOS-only.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;

use super::{ReadRequest, normalize_mac};
use crate::model::Device;

pub const SOURCE_IOKIT: &str = "iokit";
pub const SOURCE_PROFILER: &str = "system_profiler";

/// The plan's limit: `system_profiler` can take about a second.
pub const PROFILER_EVERY: Duration = Duration::from_secs(10 * 60);

/// Whether `system_profiler` should run for this read: never while Settings turns
/// it off; otherwise on *Refresh now*, on the first read, or when the last run is
/// [`PROFILER_EVERY`] old.
pub fn profiler_due(request: &ReadRequest, since_last_run: Option<Duration>) -> bool {
    request.system_profiler
        && (request.user || since_last_run.is_none_or(|age| age >= PROFILER_EVERY))
}

/// One IORegistry service with a battery, as the FFI reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IoService {
    pub product: Option<String>,
    pub battery_percent: Option<i64>,
    /// As IOKit has it, e.g. `aa-bb-cc-dd-ee-ff`.
    pub address: Option<String>,
}

/// A connected device from `system_profiler`, with whatever levels it reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfilerDevice {
    pub name: String,
    /// Normalized `AA:BB:CC:DD:EE:FF`.
    pub address: Option<String>,
    pub main: Option<u8>,
    /// "Left", "Right", "Case", …
    pub components: BTreeMap<String, u8>,
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// IOKit services → devices. The id is the Bluetooth address, or `iokit:<product>`
/// for a device without one. Several services of one device merge, keeping the
/// lowest level.
pub fn io_devices(services: &[IoService]) -> Vec<Device> {
    let mut devices: BTreeMap<String, Device> = BTreeMap::new();
    for service in services {
        let Some(level) = service.battery_percent.filter(|b| *b >= 0) else {
            continue;
        };
        let level = level.min(100) as u8;
        let product = non_empty(service.product.as_deref());
        let address = service.address.as_deref().and_then(normalize_mac);
        let id = match (&address, product) {
            (Some(address), _) => address.clone(),
            (None, Some(product)) => format!("iokit:{product}"),
            (None, None) => continue,
        };
        let name = product.map_or_else(|| id.clone(), str::to_owned);
        devices
            .entry(id.clone())
            .and_modify(|d| d.battery = d.battery.min(Some(level)))
            .or_insert_with(|| Device::new(id, name, Some(level), SOURCE_IOKIT));
    }
    devices.into_values().collect()
}

/// Parses `system_profiler SPBluetoothDataType -json`: the devices under
/// `device_connected` that report at least one level. Devices under
/// `device_not_connected` are ignored.
///
/// Levels are `device_batteryLevel<Suffix>` keys with values like `"85%"`.
/// `Main` (or no suffix) is the device's own level; any other suffix (`Left`,
/// `Right`, `Case`) becomes a component of that name.
pub fn parse_system_profiler(json: &str) -> anyhow::Result<Vec<ProfilerDevice>> {
    let root: Value = serde_json::from_str(json)?;
    let controllers = root
        .get("SPBluetoothDataType")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("no SPBluetoothDataType in the system_profiler output"))?;

    let mut devices = Vec::new();
    for controller in controllers {
        let Some(connected) = controller.get("device_connected").and_then(Value::as_array) else {
            continue;
        };
        // Each entry is a one-key object: { "<device name>": { properties } }.
        for (name, props) in connected.iter().filter_map(Value::as_object).flatten() {
            let Some(props) = props.as_object() else {
                continue;
            };
            let mut device = ProfilerDevice {
                name: name.trim().to_owned(),
                address: props
                    .get("device_address")
                    .and_then(Value::as_str)
                    .and_then(normalize_mac),
                ..ProfilerDevice::default()
            };
            for (key, value) in props {
                let Some(suffix) = key.strip_prefix("device_batteryLevel") else {
                    continue;
                };
                let Some(level) = parse_level(value) else {
                    continue;
                };
                match suffix {
                    "" | "Main" => device.main = Some(level),
                    component => {
                        device.components.insert(component.to_owned(), level);
                    }
                }
            }
            if device.main.is_some() || !device.components.is_empty() {
                devices.push(device);
            }
        }
    }
    Ok(devices)
}

/// `"85%"`, `"85 %"`, `"85"` or `85` → 85 (clamped to 100).
fn parse_level(value: &Value) -> Option<u8> {
    let level = match value {
        Value::String(s) => s.trim().trim_end_matches('%').trim().parse::<u64>().ok()?,
        Value::Number(n) => n.as_u64()?,
        _ => return None,
    };
    Some(level.min(100) as u8)
}

/// Adds the `system_profiler` devices to the IOKit ones. A device both know (same
/// address) keeps IOKit's main level and gains the profiler's components; the
/// others are added as they are.
pub fn merge(mut devices: Vec<Device>, profiler: &[ProfilerDevice]) -> Vec<Device> {
    for found in profiler {
        let id = found
            .address
            .clone()
            .unwrap_or_else(|| format!("{SOURCE_PROFILER}:{}", found.name));
        if let Some(known) = devices.iter_mut().find(|d| d.id == id) {
            known.battery = known.battery.or(found.main);
            for (component, level) in &found.components {
                known.components.entry(component.clone()).or_insert(*level);
            }
            continue;
        }
        let name = non_empty(Some(&found.name)).unwrap_or(&id).to_owned();
        let mut device = Device::new(id, name, found.main, SOURCE_PROFILER);
        device.components = found.components.clone();
        devices.push(device);
    }
    devices
}

#[cfg(target_os = "macos")]
pub use native::MacBackend;

#[cfg(target_os = "macos")]
mod native {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use super::{ProfilerDevice, io_devices, merge, parse_system_profiler, profiler_due};
    use crate::backends::{Backend, ReadRequest, SourceRead};

    const SYSTEM_PROFILER: &str = "/usr/sbin/system_profiler";
    /// A stuck `system_profiler` is killed after this.
    const PROFILER_TIMEOUT: Duration = Duration::from_secs(20);

    pub struct MacBackend {
        profiler: Mutex<ProfilerCache>,
    }

    #[derive(Default)]
    struct ProfilerCache {
        devices: Vec<ProfilerDevice>,
        last_run: Option<Instant>,
    }

    impl MacBackend {
        pub fn new() -> Self {
            Self {
                profiler: Mutex::new(ProfilerCache::default()),
            }
        }

        /// The cached `system_profiler` devices, refreshed first if they are due.
        /// Reads are serialized by the service, so holding the lock while it runs
        /// blocks nobody.
        fn profiler_devices(&self, request: &ReadRequest) -> Vec<ProfilerDevice> {
            let mut cache = self.profiler.lock().unwrap_or_else(PoisonError::into_inner);
            if !request.system_profiler {
                // Turned off in Settings: forget, so turning it on runs it at once.
                *cache = ProfilerCache::default();
                return Vec::new();
            }
            if profiler_due(request, cache.last_run.map(|t| t.elapsed())) {
                cache.last_run = Some(Instant::now());
                cache.devices = run_system_profiler().unwrap_or_else(|e| {
                    eprintln!("macos: system_profiler failed ({e}); AirPods-style levels skipped");
                    Vec::new()
                });
            }
            cache.devices.clone()
        }
    }

    impl Default for MacBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Backend for MacBackend {
        fn read(&self, request: &ReadRequest) -> SourceRead {
            match iokit::battery_services() {
                Ok(services) => SourceRead::ok(merge(
                    io_devices(&services),
                    &self.profiler_devices(request),
                )),
                Err(e) => SourceRead::failed(format!("Couldn't read devices from IOKit ({e})")),
            }
        }
    }

    /// Runs `system_profiler SPBluetoothDataType -json` with a timeout.
    pub(super) fn run_system_profiler() -> anyhow::Result<Vec<ProfilerDevice>> {
        let mut child = Command::new(SYSTEM_PROFILER)
            .args(["SPBluetoothDataType", "-json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        // Drain stdout on its own thread so a large output can't block the child.
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let reader = std::thread::spawn(move || {
            let mut output = String::new();
            stdout.read_to_string(&mut output).map(|_| output)
        });

        let deadline = Instant::now() + PROFILER_TIMEOUT;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("timed out after {} s", PROFILER_TIMEOUT.as_secs());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let output = reader
            .join()
            .map_err(|_| anyhow::anyhow!("the output reader panicked"))??;
        anyhow::ensure!(status.success(), "exited with {status}");
        parse_system_profiler(&output)
    }

    pub(super) mod iokit {
        use std::ffi::c_void;

        use core_foundation::base::{CFType, TCFType, kCFAllocatorDefault};
        use core_foundation::dictionary::CFDictionary;
        use core_foundation::number::CFNumber;
        use core_foundation::string::CFString;
        use io_kit_sys::keys::kIOServicePlane;
        use io_kit_sys::ret::kIOReturnSuccess;
        use io_kit_sys::types::{io_iterator_t, io_object_t};
        use io_kit_sys::{
            IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty,
            IORegistryEntrySearchCFProperty, IOServiceGetMatchingServices,
            kIORegistryIterateParents, kIORegistryIterateRecursively,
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
            let result = unsafe {
                IOServiceGetMatchingServices(MAIN_PORT_DEFAULT, matching_ref, &mut iterator)
            };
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

        /// A property of the entry itself.
        fn property_of(entry: &IoObject, key: &str) -> Option<CFType> {
            let key = CFString::new(key);
            // SAFETY: valid entry and key; the result follows the Create rule.
            let value = unsafe {
                IORegistryEntryCreateCFProperty(
                    entry.0,
                    key.as_concrete_TypeRef(),
                    kCFAllocatorDefault,
                    0,
                )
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
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn iokit_matching_works() {
            // Every Mac has services with a `Product` (keyboards, trackpads,
            // hubs…); this exercises matching, iteration, property reads and
            // releases without depending on a battery device being connected.
            let services = iokit::services_with("Product").expect("IOKit query");
            assert!(
                services
                    .iter()
                    .all(|s| s.battery_percent.is_none_or(|b| b >= 0))
            );
            iokit::battery_services().expect("IOKit query");
        }

        #[test]
        #[ignore = "runs system_profiler; run with --ignored"]
        fn system_profiler_runs_and_parses() {
            run_system_profiler().expect("system_profiler");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io(product: Option<&str>, battery: Option<i64>, address: Option<&str>) -> IoService {
        IoService {
            product: product.map(str::to_owned),
            battery_percent: battery,
            address: address.map(str::to_owned),
        }
    }

    fn summary(devices: &[Device]) -> Vec<(String, String, Option<u8>, &'static str)> {
        devices
            .iter()
            .map(|d| (d.id.clone(), d.name.clone(), d.battery, d.source))
            .collect()
    }

    /// Shaped like real output; names and addresses are made up.
    const PROFILER_JSON: &str = r#"{
      "SPBluetoothDataType" : [ {
        "controller_properties" : { "controller_address" : "11:22:33:44:55:66", "controller_state" : "attrib_on" },
        "device_connected" : [
          { "Sam's AirPods Pro" : {
              "device_address" : "AA:BB:CC:00:00:01",
              "device_batteryLevelCase" : "60%",
              "device_batteryLevelLeft" : "26%",
              "device_batteryLevelRight" : "22%",
              "device_minorType" : "Headphones"
          } },
          { "Desk Speaker" : { "device_address" : "AA:BB:CC:00:00:02", "device_minorType" : "Speaker" } },
          { "Studio Headphones" : { "device_address" : "AA:BB:CC:00:00:03", "device_batteryLevelMain" : "70 %" } },
          { "Magic Mouse" : { "device_address" : "AA:BB:CC:00:00:04", "device_batteryLevelMain" : "55%" } }
        ],
        "device_not_connected" : [
          { "Old Headset" : { "device_address" : "AA:BB:CC:00:00:05", "device_batteryLevelMain" : "90%" } }
        ]
      } ]
    }"#;

    #[test]
    fn system_profiler_runs_when_due() {
        let routine = ReadRequest {
            user: false,
            system_profiler: true,
        };
        let user = ReadRequest {
            user: true,
            ..routine
        };
        let off = ReadRequest {
            user: true,
            system_profiler: false,
        };
        let mins = |m: u64| Some(Duration::from_secs(m * 60));

        assert!(profiler_due(&routine, None), "first read");
        assert!(!profiler_due(&routine, mins(5)));
        assert!(profiler_due(&routine, mins(10)));
        assert!(profiler_due(&user, mins(0)), "Refresh now");
        assert!(!profiler_due(&off, None), "turned off in Settings");
    }

    #[test]
    fn iokit_services_become_devices() {
        let devices = io_devices(&[
            io(Some("Magic Mouse"), Some(18), Some("aa-bb-cc-00-00-04")),
            io(Some("Magic Keyboard"), Some(72), None),
        ]);
        assert_eq!(
            summary(&devices),
            [
                (
                    "AA:BB:CC:00:00:04".into(),
                    "Magic Mouse".into(),
                    Some(18),
                    "iokit"
                ),
                (
                    "iokit:Magic Keyboard".into(),
                    "Magic Keyboard".into(),
                    Some(72),
                    "iokit"
                ),
            ]
        );
    }

    #[test]
    fn odd_iokit_services_are_handled() {
        let devices = io_devices(&[
            io(Some("No level"), None, Some("aa-bb-cc-00-00-01")),
            io(Some("Negative"), Some(-1), Some("aa-bb-cc-00-00-02")),
            io(None, Some(50), None), // nothing to name it by
            io(None, Some(250), Some("aa-bb-cc-00-00-03")),
            // Two services of one device: the lower level wins.
            io(Some("Trackpad"), Some(40), Some("aa-bb-cc-00-00-04")),
            io(Some("Trackpad"), Some(38), Some("AA:BB:CC:00:00:04")),
        ]);
        assert_eq!(
            summary(&devices),
            [
                (
                    "AA:BB:CC:00:00:03".into(),
                    "AA:BB:CC:00:00:03".into(),
                    Some(100),
                    "iokit"
                ),
                (
                    "AA:BB:CC:00:00:04".into(),
                    "Trackpad".into(),
                    Some(38),
                    "iokit"
                ),
            ]
        );
    }

    #[test]
    fn system_profiler_output_is_parsed() {
        let devices = parse_system_profiler(PROFILER_JSON).unwrap();
        let names: Vec<_> = devices.iter().map(|d| d.name.as_str()).collect();
        // The speaker has no battery; the old headset isn't connected.
        assert_eq!(
            names,
            ["Sam's AirPods Pro", "Studio Headphones", "Magic Mouse"]
        );

        let airpods = &devices[0];
        assert_eq!(airpods.address.as_deref(), Some("AA:BB:CC:00:00:01"));
        assert_eq!(airpods.main, None);
        let components: Vec<_> = airpods
            .components
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        assert_eq!(components, [("Case", 60), ("Left", 26), ("Right", 22)]);
        assert_eq!(devices[1].main, Some(70));
    }

    #[test]
    fn unexpected_profiler_output_is_an_error_or_empty() {
        assert!(parse_system_profiler("not json").is_err());
        assert!(parse_system_profiler(r#"{"SPOtherDataType": []}"#).is_err());
        // Bluetooth off or no devices: no device_connected list at all.
        let empty = r#"{"SPBluetoothDataType": [{"controller_properties": {}}]}"#;
        assert!(parse_system_profiler(empty).unwrap().is_empty());
    }

    #[test]
    fn levels_are_parsed_leniently() {
        let level = |v: Value| parse_level(&v);
        assert_eq!(level(Value::from("85%")), Some(85));
        assert_eq!(level(Value::from(" 7 % ")), Some(7));
        assert_eq!(level(Value::from(64)), Some(64));
        assert_eq!(level(Value::from("120%")), Some(100));
        assert_eq!(level(Value::from("n/a")), None);
        assert_eq!(level(Value::from(-5)), None);
        assert_eq!(level(Value::Null), None);
    }

    #[test]
    fn profiler_devices_merge_with_iokit_by_address() {
        let iokit = io_devices(&[io(Some("Magic Mouse"), Some(18), Some("aa-bb-cc-00-00-04"))]);
        let profiler = parse_system_profiler(PROFILER_JSON).unwrap();
        let devices = merge(iokit, &profiler);
        assert_eq!(
            summary(&devices),
            [
                // IOKit's level wins over the profiler's 55 %.
                (
                    "AA:BB:CC:00:00:04".into(),
                    "Magic Mouse".into(),
                    Some(18),
                    "iokit"
                ),
                (
                    "AA:BB:CC:00:00:01".into(),
                    "Sam's AirPods Pro".into(),
                    None,
                    "system_profiler"
                ),
                (
                    "AA:BB:CC:00:00:03".into(),
                    "Studio Headphones".into(),
                    Some(70),
                    "system_profiler"
                ),
            ]
        );
        let airpods = &devices[1];
        assert_eq!(airpods.effective_battery(), Some(22)); // the case is ignored
    }

    #[test]
    fn a_profiler_device_without_address_gets_a_name_based_id() {
        let profiler = [ProfilerDevice {
            name: "Mystery Buds".into(),
            main: Some(40),
            ..ProfilerDevice::default()
        }];
        let devices = merge(Vec::new(), &profiler);
        assert_eq!(devices[0].id, "system_profiler:Mystery Buds");
    }
}
