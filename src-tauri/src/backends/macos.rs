//! macOS: the connected Bluetooth devices, from IOKit every read and a rate-limited
//! `system_profiler` (PLAN §4.3).
//!
//! - **IOKit (cheap, every read):**
//!   - every IORegistry service that has a `BatteryPercent` property, whatever its
//!     class (Apple's class names change between macOS versions), with `Product` and
//!     `DeviceAddress` from the service or its parents: Magic Mouse, Keyboard,
//!     Trackpad and many other HID devices;
//!   - every HID device on Bluetooth (`Transport` "Bluetooth" or
//!     "BluetoothLowEnergy") with its name, address and top-level usages, so a
//!     keyboard, mouse or controller that reports no level shows too, with its kind.
//! - **`system_profiler SPBluetoothDataType -json` (expensive):** every connected
//!   device, with its type (`device_minorType`) and its `device_batteryLevel*` keys:
//!   AirPods and Beats Left/Right/Case, headphones, speakers… It runs at most once a
//!   minute and on *Refresh now*; the result is cached between runs, a failure too.
//!
//! The two are merged by Bluetooth address: IOKit's main level wins; the profiler's
//! name (the one System Settings shows) and type win.
//!
//! Whether a device charges comes from macOS's list of power sources (what `pmset -g
//! accps` prints), matched by name: accessories that report it, such as Apple's
//! keyboards, mice and trackpads, are listed there.
//!
//! The profiler words the type in the user's language ("Clavier"), so it is looked up
//! in CoreBluetooth's own table of type names in every language macOS has
//! (`CBLocalizable.loctable`), which gives its key (`bt_type_keyboard`) and so its kind
//! ([`super::kind`]). An English table stands in if that file can't be read.
//!
//! The parsing below is pure and compiled on every OS so it is tested everywhere;
//! only the process and file code at the bottom is macOS-only. The IOKit calls are in
//! `backends/iokit.rs`.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use serde_json::Value;

use super::kind::{HidUsage, kind_from_bt_type_key, kinds_from_hid_usages};
use super::{ReadRequest, normalize_mac};
use crate::model::{Charge, Device, Kind};

pub const SOURCE_IOKIT: &str = "iokit";
pub const SOURCE_PROFILER: &str = "system_profiler";

/// `system_profiler` takes about a second: at most once a minute (PLAN §10).
pub const PROFILER_EVERY: Duration = Duration::from_secs(60);

/// What the reading says while `system_profiler` fails; IOKit's devices still show.
pub const PROFILER_PROBLEM: &str = "Couldn't read Bluetooth audio devices";

/// Whether `system_profiler` should run for this read: on *Refresh now*, on the first
/// read, or when the last run is [`PROFILER_EVERY`] old.
pub fn profiler_due(request: &ReadRequest, since_last_run: Option<Duration>) -> bool {
    request.user || since_last_run.is_none_or(|age| age >= PROFILER_EVERY)
}

/// One IORegistry service with a battery, as the FFI reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IoService {
    pub product: Option<String>,
    pub battery_percent: Option<i64>,
    /// As IOKit has it, e.g. `aa-bb-cc-dd-ee-ff`.
    pub address: Option<String>,
}

/// A HID device on Bluetooth, as the FFI reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BluetoothHid {
    pub product: Option<String>,
    /// As IOKit has it, e.g. `aa-bb-cc-dd-ee-ff`.
    pub address: Option<String>,
    /// Its top-level usages.
    pub usages: Vec<HidUsage>,
}

/// A connected device from `system_profiler`, with whatever levels it reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfilerDevice {
    pub name: String,
    /// Normalized `AA:BB:CC:DD:EE:FF`.
    pub address: Option<String>,
    /// `device_minorType`, in the user's language: "Headphones", "Clavier"…
    pub minor_type: Option<String>,
    pub main: Option<u8>,
    /// "Left", "Right", "Case", …
    pub components: BTreeMap<String, u8>,
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// A device's id and name: its Bluetooth address, or `iokit:<product>` without one;
/// named by its product, or else by its id.
fn identity(address: Option<&str>, product: Option<&str>) -> Option<(String, String)> {
    let product = non_empty(product);
    let id = match (address.and_then(normalize_mac), product) {
        (Some(address), _) => address,
        (None, Some(product)) => format!("iokit:{product}"),
        (None, None) => return None,
    };
    let name = product.map_or_else(|| id.clone(), str::to_owned);
    Some((id, name))
}

/// IOKit's devices: the services with a battery, then the Bluetooth HID devices,
/// which add their kinds and list the devices that report no level. Several entries
/// of one device merge, keeping the lowest level.
pub fn io_devices(services: &[IoService], hids: &[BluetoothHid]) -> Vec<Device> {
    let mut devices: BTreeMap<String, Device> = BTreeMap::new();
    for service in services {
        let Some(level) = service.battery_percent.filter(|b| *b >= 0) else {
            continue;
        };
        let level = level.min(100) as u8;
        let Some((id, name)) = identity(service.address.as_deref(), service.product.as_deref())
        else {
            continue;
        };
        devices
            .entry(id.clone())
            .and_modify(|d| d.battery = d.battery.min(Some(level)))
            .or_insert_with(|| Device::new(id, name, Some(level), SOURCE_IOKIT));
    }
    for hid in hids {
        let Some((id, name)) = identity(hid.address.as_deref(), hid.product.as_deref()) else {
            continue;
        };
        let device = devices
            .entry(id.clone())
            .or_insert_with(|| Device::new(id, name, None, SOURCE_IOKIT));
        device.kinds.extend(kinds_from_hid_usages(&hid.usages));
        device.kinds.sort_unstable();
        device.kinds.dedup();
    }
    devices.into_values().collect()
}

/// Parses `system_profiler SPBluetoothDataType -json`: every device under
/// `device_connected`, with its type and levels. Devices under `device_not_connected`
/// are ignored.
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
            let text = |key: &str| non_empty(props.get(key).and_then(Value::as_str));
            let mut device = ProfilerDevice {
                name: name.trim().to_owned(),
                address: text("device_address").and_then(normalize_mac),
                minor_type: text("device_minorType").map(str::to_owned),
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
            devices.push(device);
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

/// macOS's Bluetooth device type names, lowercased, each with its CoreBluetooth key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceTypes(HashMap<String, String>);

impl DeviceTypes {
    /// From CoreBluetooth's table (language → key → name), its `bt_type_*` keys only.
    /// English goes first, then the other languages by code; where two keys share a
    /// name, the first keeps it.
    pub fn from_tables(tables: &BTreeMap<String, BTreeMap<String, String>>) -> Self {
        let english = tables.get_key_value("en");
        let others = tables.iter().filter(|(language, _)| *language != "en");
        let mut names = HashMap::new();
        for (_, table) in english.into_iter().chain(others) {
            for (key, name) in table.iter().filter(|(key, _)| key.starts_with("bt_type_")) {
                names
                    .entry(name.trim().to_lowercase())
                    .or_insert_with(|| key.clone());
            }
        }
        Self(names)
    }

    /// CoreBluetooth's English names, for when its table can't be read.
    pub fn english() -> Self {
        Self(
            ENGLISH
                .iter()
                .map(|&(name, key)| (name.to_owned(), key.to_owned()))
                .collect(),
        )
    }

    /// The kind of a type as `system_profiler` words it.
    pub fn kind(&self, minor_type: &str) -> Option<Kind> {
        kind_from_bt_type_key(self.0.get(&minor_type.trim().to_lowercase())?)
    }
}

/// CoreBluetooth's English names of the types that have a kind, lowercased.
const ENGLISH: &[(&str, &str)] = &[
    ("a2dp", "bt_type_a2dp"),
    ("camera", "bt_type_camera"),
    ("car stereo", "bt_type_car_stereo"),
    ("card reader", "bt_type_card_reader"),
    ("computer", "bt_type_generic_computer"),
    ("cordless phone", "bt_type_cordless_phone"),
    ("desktop computer", "bt_type_desktop_computer"),
    ("display", "bt_type_display"),
    ("gamepad", "bt_type_gamepad"),
    ("handsfree", "bt_type_handsfree"),
    ("headphones", "bt_type_headphones"),
    ("headset", "bt_type_headset"),
    ("hearing aid", "bt_type_hearing_aid"),
    ("hi-fi stereo", "bt_type_hifi_stereo"),
    ("joystick", "bt_type_joystick"),
    ("keyboard", "bt_type_keyboard"),
    ("laptop computer", "bt_type_laptop_computer"),
    ("magic trackpad", "bt_type_apple_trackpad"),
    ("microphone", "bt_type_microphone"),
    ("mobile phone", "bt_type_mobile_phone"),
    ("mouse", "bt_type_mouse"),
    ("phone", "bt_type_generic_phone"),
    ("portable audio", "bt_type_portable_audio"),
    ("printer", "bt_type_printer"),
    ("remote control", "bt_type_remote_control"),
    ("scanner", "bt_type_scanner"),
    ("speaker", "bt_type_speaker"),
    ("toy controller", "bt_type_toy_controller"),
    ("video camera", "bt_type_video_camera"),
    ("video display", "bt_type_video_display"),
    ("watch", "bt_type_watch"),
];

/// Adds the `system_profiler` devices to IOKit's. A device both know (same address)
/// keeps IOKit's main level, gains the profiler's components, and takes the
/// profiler's name and type when it has them; the others are added as they are.
pub fn merge(
    mut devices: Vec<Device>,
    profiler: &[ProfilerDevice],
    types: &DeviceTypes,
) -> Vec<Device> {
    for found in profiler {
        let name = non_empty(Some(&found.name));
        let id = match (&found.address, name) {
            (Some(address), _) => address.clone(),
            (None, Some(name)) => format!("{SOURCE_PROFILER}:{name}"),
            (None, None) => continue,
        };
        let kind = found.minor_type.as_deref().and_then(|t| types.kind(t));
        if let Some(known) = devices.iter_mut().find(|d| d.id == id) {
            known.battery = known.battery.or(found.main);
            for (component, level) in &found.components {
                known.components.entry(component.clone()).or_insert(*level);
            }
            if let Some(name) = name {
                name.clone_into(&mut known.name);
            }
            if let Some(kind) = kind {
                known.kinds = vec![kind];
            }
            continue;
        }
        let name = name.unwrap_or(&id).to_owned();
        let mut device = Device::new(id, name, found.main, SOURCE_PROFILER).kinds(kind);
        device.components = found.components.clone();
        devices.push(device);
    }
    devices
}

/// An accessory in macOS's list of power sources: its name and what it says about
/// charging. The Mac's own battery isn't one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerSource {
    pub name: String,
    pub charge: Charge,
}

/// What a power source's description says about charging, from its `Is Charging`,
/// `Is Charged` and `Power Source State` ("AC Power" or "Battery Power").
pub fn power_source_charge(
    is_charging: Option<bool>,
    is_charged: Option<bool>,
    state: Option<&str>,
) -> Option<Charge> {
    match (is_charging, is_charged, state) {
        (Some(true), _, _) => Some(Charge::Charging),
        (_, Some(true), Some("AC Power")) => Some(Charge::Full),
        (Some(false), _, Some("AC Power" | "Battery Power")) | (None, _, Some("Battery Power")) => {
            Some(Charge::NotCharging)
        }
        _ => None,
    }
}

/// Gives a device the charge of the power source with its name. Only a name that one
/// device and one power source have counts: two "Magic Mouse" can't be told apart.
pub fn attach_power_sources(devices: &mut [Device], sources: &[PowerSource]) {
    for source in sources {
        if sources.iter().filter(|s| s.name == source.name).count() > 1 {
            continue;
        }
        let mut named = devices.iter_mut().filter(|d| d.name == source.name);
        if let (Some(device), None) = (named.next(), named.next()) {
            device.charge = Some(source.charge);
        }
    }
}

#[cfg(target_os = "macos")]
pub use native::MacBackend;

#[cfg(target_os = "macos")]
mod native {
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::time::{Duration, Instant};

    use anyhow::Context;
    use core_foundation::ConcreteCFType;
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::data::CFData;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::propertylist::{
        CFPropertyList, create_with_data, kCFPropertyListImmutable,
    };
    use core_foundation::string::CFString;

    use super::{
        DeviceTypes, PROFILER_PROBLEM, PowerSource, ProfilerDevice, attach_power_sources,
        io_devices, merge, parse_system_profiler, power_source_charge, profiler_due,
    };
    use crate::backends::{Backend, ReadRequest, SourceRead, iokit, note_once};

    const SYSTEM_PROFILER: &str = "/usr/sbin/system_profiler";
    /// A stuck `system_profiler` is killed after this.
    const PROFILER_TIMEOUT: Duration = Duration::from_secs(20);
    /// CoreBluetooth's device type names, in every language macOS has.
    const LOCTABLE: &str =
        "/System/Library/Frameworks/CoreBluetooth.framework/Resources/CBLocalizable.loctable";

    pub struct MacBackend {
        profiler: Mutex<ProfilerCache>,
    }

    #[derive(Default)]
    struct ProfilerCache {
        devices: Vec<ProfilerDevice>,
        /// The last run failed: the reading says so until a run works.
        failed: bool,
        last_run: Option<Instant>,
    }

    impl MacBackend {
        pub fn new() -> Self {
            Self {
                profiler: Mutex::new(ProfilerCache::default()),
            }
        }

        /// The cached `system_profiler` devices, refreshed first if they are due, and
        /// whether the last run failed. Reads are serialized by the service, so
        /// holding the lock while it runs blocks nobody.
        fn profiler_devices(&self, request: &ReadRequest) -> (Vec<ProfilerDevice>, bool) {
            let mut cache = self.profiler.lock().unwrap_or_else(PoisonError::into_inner);
            if profiler_due(request, cache.last_run.map(|t| t.elapsed())) {
                cache.last_run = Some(Instant::now());
                match run_system_profiler() {
                    Ok(devices) => {
                        cache.devices = devices;
                        cache.failed = false;
                    }
                    Err(e) => {
                        note_once("macos", &format!("system_profiler failed ({e:#})"));
                        cache.devices = Vec::new();
                        cache.failed = true;
                    }
                }
            }
            (cache.devices.clone(), cache.failed)
        }
    }

    impl Default for MacBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Backend for MacBackend {
        fn read(&self, request: &ReadRequest) -> SourceRead {
            let mut problems = Vec::new();
            let services = iokit::battery_services().unwrap_or_else(|e| {
                problems.push(format!("Couldn't read devices from IOKit ({e})"));
                Vec::new()
            });
            let hids = iokit::bluetooth_hid_devices().unwrap_or_else(|e| {
                note_once(
                    "macos",
                    &format!("couldn't read the Bluetooth HID devices ({e})"),
                );
                Vec::new()
            });
            let (profiler, failed) = self.profiler_devices(request);
            if failed {
                problems.push(PROFILER_PROBLEM.to_owned());
            }
            let mut devices = merge(io_devices(&services, &hids), &profiler, device_types());
            attach_power_sources(&mut devices, &power_sources());
            SourceRead { devices, problems }
        }
    }

    /// The accessories in macOS's list of power sources, with what each says about
    /// charging. Nothing is asked of the devices: macOS keeps the list. The Mac's own
    /// battery is left out, and so are the parts of a device (AirPods' left, right and
    /// case), whose charge isn't the device's.
    fn power_sources() -> Vec<PowerSource> {
        use std::collections::HashMap;

        use core_foundation::array::CFArray;
        use core_foundation::boolean::CFBoolean;
        use io_kit_sys::ps::power_sources::{
            IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList, IOPSGetPowerSourceDescription,
        };

        // SAFETY: the snapshot follows the Create rule; null when there is none.
        let blob = unsafe { IOPSCopyPowerSourcesInfo() };
        if blob.is_null() {
            return Vec::new();
        }
        // SAFETY: non-null, and ours to release.
        let blob = unsafe { CFType::wrap_under_create_rule(blob) };
        // SAFETY: the list follows the Create rule; null when there is none.
        let list = unsafe { IOPSCopyPowerSourcesList(blob.as_CFTypeRef()) };
        if list.is_null() {
            return Vec::new();
        }
        // SAFETY: non-null, and ours to release.
        let list: CFArray = unsafe { CFArray::wrap_under_create_rule(list) };
        list.iter()
            .filter_map(|source| {
                // SAFETY: both come from the snapshot, which outlives this; the
                // description follows the Get rule and `cf` retains it.
                let description =
                    unsafe { IOPSGetPowerSourceDescription(blob.as_CFTypeRef(), *source) };
                let description = cf::<CFDictionary>(description.cast())?;
                let (keys, values) = description.get_keys_and_values();
                let fields: HashMap<String, *const c_void> = keys
                    .into_iter()
                    .zip(values)
                    .filter_map(|(key, value)| Some((cf::<CFString>(key)?.to_string(), value)))
                    .collect();
                let text = |key: &str| {
                    fields
                        .get(key)
                        .and_then(|&value| cf::<CFString>(value))
                        .map(|text| text.to_string())
                };
                let flag = |key: &str| {
                    fields
                        .get(key)
                        .and_then(|&value| cf::<CFBoolean>(value))
                        .map(bool::from)
                };
                if text("Type").as_deref() == Some("InternalBattery")
                    || fields.contains_key("Part Identity")
                    || flag("Is Present") == Some(false)
                {
                    return None;
                }
                let name = text("Name").filter(|name| !name.trim().is_empty())?;
                let charge = power_source_charge(
                    flag("Is Charging"),
                    flag("Is Charged"),
                    text("Power Source State").as_deref(),
                )?;
                Some(PowerSource { name, charge })
            })
            .collect()
    }

    /// The device type names, read once per run.
    fn device_types() -> &'static DeviceTypes {
        static TYPES: OnceLock<DeviceTypes> = OnceLock::new();
        TYPES.get_or_init(|| match read_loctable() {
            Ok(tables) => DeviceTypes::from_tables(&tables),
            Err(e) => {
                note_once(
                    "macos",
                    &format!("couldn't read the Bluetooth type names ({e:#}); using English"),
                );
                DeviceTypes::english()
            }
        })
    }

    /// CoreBluetooth's `bt_type_*` names: language → key → name.
    pub(super) fn read_loctable() -> anyhow::Result<BTreeMap<String, BTreeMap<String, String>>> {
        let bytes = std::fs::read(LOCTABLE).context("reading it")?;
        let (plist, _format) =
            create_with_data(CFData::from_buffer(&bytes), kCFPropertyListImmutable)
                .map_err(|e| anyhow::anyhow!("parsing it: {}", e.description()))?;
        // SAFETY: CFPropertyListCreateWithData's result follows the Create rule.
        let plist = unsafe { CFPropertyList::wrap_under_create_rule(plist) };
        let root = plist
            .downcast_into::<CFDictionary>()
            .context("not a dictionary")?;
        let mut tables = BTreeMap::new();
        let (languages, values) = root.get_keys_and_values();
        for (language, table) in languages.into_iter().zip(values) {
            let (Some(language), Some(table)) =
                (cf::<CFString>(language), cf::<CFDictionary>(table))
            else {
                continue;
            };
            let (keys, names) = table.get_keys_and_values();
            let names: BTreeMap<String, String> = keys
                .into_iter()
                .zip(names)
                .filter_map(|(key, name)| {
                    let key = cf::<CFString>(key)?.to_string();
                    if !key.starts_with("bt_type_") {
                        return None;
                    }
                    Some((key, cf::<CFString>(name)?.to_string()))
                })
                .collect();
            if !names.is_empty() {
                tables.insert(language.to_string(), names);
            }
        }
        anyhow::ensure!(tables.contains_key("en"), "it has no English names");
        Ok(tables)
    }

    /// A CF object its collection keeps alive, retained, if it has this type.
    fn cf<T: ConcreteCFType>(value: *const c_void) -> Option<T> {
        if value.is_null() {
            return None;
        }
        // SAFETY: a non-null CF object its collection keeps alive; retained here.
        unsafe { CFType::wrap_under_get_rule(value) }.downcast_into::<T>()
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

    #[cfg(test)]
    mod tests {
        use super::super::{DeviceTypes, ENGLISH};
        use super::*;
        use crate::model::Kind;

        #[test]
        #[ignore = "runs system_profiler; run with --ignored"]
        fn system_profiler_runs_and_parses() {
            run_system_profiler().expect("system_profiler");
        }

        #[test]
        fn corebluetooths_names_load_and_agree_with_the_english_ones() {
            // A system file, read only; nothing about the user's devices.
            let types = DeviceTypes::from_tables(&read_loctable().expect("the loctable"));
            let english = DeviceTypes::english();
            for (name, _) in ENGLISH {
                assert_eq!(types.kind(name), english.kind(name), "{name}");
            }
            assert_eq!(types.kind("Keyboard"), Some(Kind::Keyboard));
            assert_eq!(types.kind("Clavier"), Some(Kind::Keyboard));
            assert_eq!(types.kind("Magic Trackpad"), Some(Kind::Touchpad));
        }

        #[test]
        fn the_power_sources_read_without_asking_any_device() {
            // macOS's own list; the names aren't printed.
            for source in power_sources() {
                assert!(!source.name.trim().is_empty());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_power_source_says_whether_it_charges() {
        let ac = Some("AC Power");
        let battery = Some("Battery Power");
        assert_eq!(
            power_source_charge(Some(true), None, ac),
            Some(Charge::Charging)
        );
        assert_eq!(
            power_source_charge(Some(true), None, None),
            Some(Charge::Charging)
        );
        assert_eq!(
            power_source_charge(Some(false), Some(true), ac),
            Some(Charge::Full)
        );
        assert_eq!(
            power_source_charge(Some(false), Some(false), ac),
            Some(Charge::NotCharging)
        );
        assert_eq!(
            power_source_charge(Some(false), None, battery),
            Some(Charge::NotCharging)
        );
        assert_eq!(
            power_source_charge(None, None, battery),
            Some(Charge::NotCharging)
        );
        // On power, but nothing said about charging: no telling.
        assert_eq!(power_source_charge(None, None, ac), None);
        assert_eq!(power_source_charge(None, None, None), None);
    }

    #[test]
    fn a_power_source_gives_its_charge_to_the_one_device_with_its_name() {
        let source = |name: &str, charge| PowerSource {
            name: name.into(),
            charge,
        };
        let mut devices = vec![
            Device::new(
                "AA:BB:CC:DD:EE:01",
                "Magic Keyboard",
                Some(80),
                SOURCE_IOKIT,
            ),
            Device::new("AA:BB:CC:DD:EE:02", "Magic Mouse", Some(50), SOURCE_IOKIT),
            Device::new("AA:BB:CC:DD:EE:03", "Magic Mouse", Some(40), SOURCE_IOKIT),
            Device::new("AA:BB:CC:DD:EE:04", "Trackpad", Some(30), SOURCE_IOKIT),
        ];
        attach_power_sources(
            &mut devices,
            &[
                source("Magic Keyboard", Charge::Charging),
                // Two devices with this name: neither gets it.
                source("Magic Mouse", Charge::Full),
                // Two sources with this name: no telling which is which.
                source("Trackpad", Charge::Charging),
                source("Trackpad", Charge::NotCharging),
                source("Somebody's Headphones", Charge::Charging),
            ],
        );
        let charges: Vec<_> = devices.iter().map(|d| d.charge).collect();
        assert_eq!(charges, [Some(Charge::Charging), None, None, None]);
    }

    fn io(product: Option<&str>, battery: Option<i64>, address: Option<&str>) -> IoService {
        IoService {
            product: product.map(str::to_owned),
            battery_percent: battery,
            address: address.map(str::to_owned),
        }
    }

    fn hid(product: Option<&str>, address: Option<&str>, usages: &[(u16, u16)]) -> BluetoothHid {
        BluetoothHid {
            product: product.map(str::to_owned),
            address: address.map(str::to_owned),
            usages: usages
                .iter()
                .map(|&(page, usage)| HidUsage::new(page, usage))
                .collect(),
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
              "device_minorType" : "Headphones",
              "device_rssi" : "-52"
          } },
          { "Desk Speaker" : { "device_address" : "AA:BB:CC:00:00:02", "device_minorType" : "Speaker" } },
          { "Studio Headphones" : { "device_address" : "AA:BB:CC:00:00:03", "device_batteryLevelMain" : "70 %" } },
          { "Sam's Mouse" : { "device_address" : "AA:BB:CC:00:00:04", "device_batteryLevelMain" : "55%", "device_minorType" : "Souris" } }
        ],
        "device_not_connected" : [
          { "Old Headset" : { "device_address" : "AA:BB:CC:00:00:05", "device_batteryLevelMain" : "90%" } }
        ]
      } ]
    }"#;

    /// CoreBluetooth's table in two languages, cut down.
    fn tables() -> BTreeMap<String, BTreeMap<String, String>> {
        let table = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|&(key, name)| (key.to_owned(), name.to_owned()))
                .collect()
        };
        BTreeMap::from([
            (
                "en".to_owned(),
                table(&[
                    ("bt_type_mouse", "Mouse"),
                    ("bt_type_headphones", "Headphones"),
                    ("bt_type_speaker", "Speaker"),
                    ("bt_type_display", "Display"),
                    ("apple_magic_keyboard", "Magic Keyboard"),
                ]),
            ),
            (
                "fr".to_owned(),
                table(&[
                    ("bt_type_mouse", "Souris"),
                    ("bt_type_keyboard", " Clavier "),
                    // Shares English's name for another key: English keeps it.
                    ("bt_type_video_display", "Display"),
                ]),
            ),
        ])
    }

    #[test]
    fn system_profiler_runs_once_a_minute_and_on_refresh() {
        let routine = ReadRequest::default();
        let user = ReadRequest {
            user: true,
            ..routine
        };
        let secs = |s: u64| Some(Duration::from_secs(s));
        assert!(profiler_due(&routine, None), "first read");
        assert!(!profiler_due(&routine, secs(59)));
        assert!(profiler_due(&routine, secs(60)));
        assert!(profiler_due(&user, secs(0)), "Refresh now");
    }

    #[test]
    fn iokit_services_become_devices() {
        let devices = io_devices(
            &[
                io(Some("Magic Mouse"), Some(18), Some("aa-bb-cc-00-00-04")),
                io(Some("Magic Keyboard"), Some(72), None),
            ],
            &[],
        );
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
        let devices = io_devices(
            &[
                io(Some("No level"), None, Some("aa-bb-cc-00-00-01")),
                io(Some("Negative"), Some(-1), Some("aa-bb-cc-00-00-02")),
                io(None, Some(50), None), // nothing to name it by
                io(None, Some(250), Some("aa-bb-cc-00-00-03")),
                // Two services of one device: the lower level wins.
                io(Some("Trackpad"), Some(40), Some("aa-bb-cc-00-00-04")),
                io(Some("Trackpad"), Some(38), Some("AA:BB:CC:00:00:04")),
            ],
            &[],
        );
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
    fn bluetooth_hid_devices_list_with_their_kinds_and_add_them_to_known_ones() {
        let devices = io_devices(
            &[io(Some("Magic Mouse"), Some(18), Some("aa-bb-cc-00-00-04"))],
            &[
                // The mouse's HID device: its kind, under IOKit's name and level.
                hid(Some("Mouse"), Some("aa-bb-cc-00-00-04"), &[(0x01, 0x02)]),
                // A controller that reports no level, with two HID devices.
                hid(
                    Some("Wireless Controller"),
                    Some("aa-bb-cc-00-00-07"),
                    &[(0x01, 0x05)],
                ),
                hid(
                    Some("Wireless Controller"),
                    Some("aa-bb-cc-00-00-07"),
                    &[(0xFF00, 1)],
                ),
                // Nothing to name it by.
                hid(None, None, &[(0x01, 0x06)]),
            ],
        );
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
                    "AA:BB:CC:00:00:07".into(),
                    "Wireless Controller".into(),
                    None,
                    "iokit"
                ),
            ]
        );
        assert_eq!(devices[0].kinds, [Kind::Mouse]);
        assert_eq!(devices[1].kinds, [Kind::Gamepad]);
    }

    #[test]
    fn system_profiler_output_is_parsed() {
        let devices = parse_system_profiler(PROFILER_JSON).unwrap();
        let names: Vec<_> = devices.iter().map(|d| d.name.as_str()).collect();
        // Every connected device, a level or not; the old headset isn't connected.
        assert_eq!(
            names,
            [
                "Sam's AirPods Pro",
                "Desk Speaker",
                "Studio Headphones",
                "Sam's Mouse"
            ]
        );
        let types: Vec<_> = devices.iter().map(|d| d.minor_type.as_deref()).collect();
        assert_eq!(
            types,
            [Some("Headphones"), Some("Speaker"), None, Some("Souris")]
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
        assert_eq!(devices[1].main, None);
        assert_eq!(devices[2].main, Some(70));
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
    fn device_types_are_looked_up_in_any_language() {
        let types = DeviceTypes::from_tables(&tables());
        assert_eq!(types.kind("Mouse"), Some(Kind::Mouse));
        assert_eq!(types.kind("souris"), Some(Kind::Mouse));
        assert_eq!(types.kind("CLAVIER"), Some(Kind::Keyboard));
        assert_eq!(types.kind(" Headphones "), Some(Kind::Headphones));
        assert_eq!(types.kind("Display"), Some(Kind::Display));
        // Keys that aren't types, and names no table has.
        assert_eq!(types.kind("Magic Keyboard"), None);
        assert_eq!(types.kind("Glasses"), None);
        assert_eq!(types.kind(""), None);
        let english_first = DeviceTypes::from_tables(&tables());
        assert_eq!(
            english_first.0.get("display").map(String::as_str),
            Some("bt_type_display")
        );
    }

    #[test]
    fn the_english_names_all_have_a_kind() {
        let english = DeviceTypes::english();
        for (name, key) in ENGLISH {
            assert_eq!(*name, name.to_lowercase(), "{name}");
            assert!(english.kind(name).is_some(), "{key}");
        }
        assert_eq!(english.kind("Magic Trackpad"), Some(Kind::Touchpad));
        assert_eq!(english.kind("Phone"), Some(Kind::Phone));
    }

    #[test]
    fn profiler_devices_merge_with_iokit_by_address() {
        let iokit = io_devices(
            &[io(Some("Magic Mouse"), Some(18), Some("aa-bb-cc-00-00-04"))],
            &[hid(
                Some("Mouse"),
                Some("aa-bb-cc-00-00-04"),
                &[(0x01, 0x02), (0x01, 0x06)],
            )],
        );
        let profiler = parse_system_profiler(PROFILER_JSON).unwrap();
        let devices = merge(iokit, &profiler, &DeviceTypes::from_tables(&tables()));
        assert_eq!(
            summary(&devices),
            [
                // IOKit's level wins over the profiler's 55 %; the name System
                // Settings shows wins over IOKit's product.
                (
                    "AA:BB:CC:00:00:04".into(),
                    "Sam's Mouse".into(),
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
                    "AA:BB:CC:00:00:02".into(),
                    "Desk Speaker".into(),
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
        // The profiler's type ("Souris") wins over the HID usages (mouse, keyboard).
        assert_eq!(devices[0].kinds, [Kind::Mouse]);
        assert_eq!(devices[1].kinds, [Kind::Headphones]);
        assert_eq!(devices[1].effective_battery(), Some(22)); // the case is ignored
        assert_eq!(devices[2].kinds, [Kind::Speaker]);
        assert_eq!(devices[3].kinds, []);
    }

    #[test]
    fn without_a_profiler_type_iokit_s_kinds_stay() {
        let iokit = io_devices(
            &[],
            &[hid(Some("Pad"), Some("aa-bb-cc-00-00-09"), &[(0x01, 0x05)])],
        );
        let profiler = [ProfilerDevice {
            name: "Game Pad".into(),
            address: Some("AA:BB:CC:00:00:09".into()),
            minor_type: Some("Something New".into()),
            ..ProfilerDevice::default()
        }];
        let devices = merge(iokit, &profiler, &DeviceTypes::english());
        assert_eq!(devices.len(), 1);
        assert_eq!(
            (devices[0].name.as_str(), &devices[0].kinds[..]),
            ("Game Pad", &[Kind::Gamepad][..])
        );
    }

    #[test]
    fn a_profiler_device_without_address_gets_a_name_based_id() {
        let profiler = [
            ProfilerDevice {
                name: "Mystery Buds".into(),
                main: Some(40),
                ..ProfilerDevice::default()
            },
            // Nothing to know it by.
            ProfilerDevice {
                name: "  ".into(),
                ..ProfilerDevice::default()
            },
        ];
        let devices = merge(Vec::new(), &profiler, &DeviceTypes::english());
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "system_profiler:Mystery Buds");
    }
}
