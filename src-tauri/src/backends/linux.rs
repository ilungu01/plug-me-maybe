//! Linux: BlueZ over D-Bus (system bus, `org.bluez`), plus the kernel's batteries of
//! Bluetooth HID devices (PLAN §4.3).
//!
//! - **Read:** `ObjectManager.GetManagedObjects` on `/`. Every `org.bluez.Device1`
//!   that is connected and paired (or bonded, or cable-paired), with its
//!   `org.bluez.Battery1` level if it has one. BlueZ can also publish per-component
//!   batteries (e.g. left/right earbud) as separate `Battery1` objects linked to their
//!   device; those become components.
//! - **Kind:** the device's GAP appearance, then its Class of Device, then BlueZ's
//!   icon name, then its service UUIDs ([`super::kind`]).
//! - **Kernel batteries:** classic Bluetooth HID devices (PlayStation and Switch
//!   controllers, Apple Magic devices) report their level only to the kernel, as a
//!   power_supply of their HID device (bus `0005`). A device BlueZ gives no level
//!   takes that one, matched by the HID device's address (`HID_UNIQ`).
//! - **Events:** `InterfacesAdded`/`InterfacesRemoved`, `PropertiesChanged` under
//!   `/org/bluez`, and BlueZ (re)starting. A relevant signal triggers a re-read after
//!   500 ms, so a burst of signals costs one read. The service's interval poll stays
//!   as a safety net.
//!
//! The parsing below is pure and compiled on every OS so it is tested everywhere;
//! only the D-Bus I/O at the bottom is Linux-only.

use std::collections::{BTreeMap, HashSet};

use super::kind::{kind_from_appearance, kind_from_label, kind_from_uuids, kinds_from_cod, uuid16};
use super::usb::PowerSupply;
use crate::model::{Device, Kind};

pub const SOURCE: &str = "bluez";
pub const DEVICE_IFACE: &str = "org.bluez.Device1";
pub const BATTERY_IFACE: &str = "org.bluez.Battery1";

/// Shown when BlueZ isn't running or installed.
pub const NOT_AVAILABLE: &str = "Bluetooth service not available";

/// The few D-Bus value types we look at; everything else is `Other`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prop {
    Bool(bool),
    Byte(u8),
    /// `Appearance`.
    U16(u16),
    /// `Class`.
    U32(u32),
    Str(String),
    Path(String),
    /// `UUIDs`: the strings of an array.
    Strs(Vec<String>),
    Other,
}

/// Property name → value.
pub type Props = BTreeMap<String, Prop>;
/// Interface name → properties.
pub type Interfaces = BTreeMap<String, Props>;
/// Object path → interfaces: the shape of `GetManagedObjects`.
pub type Objects = BTreeMap<String, Interfaces>;

fn str_prop<'a>(props: &'a Props, key: &str) -> Option<&'a str> {
    match props.get(key) {
        Some(Prop::Str(s)) if !s.trim().is_empty() => Some(s),
        _ => None,
    }
}

fn byte_prop(props: &Props, key: &str) -> Option<u8> {
    match props.get(key) {
        Some(Prop::Byte(b)) => Some((*b).min(100)),
        _ => None,
    }
}

/// Connected, paired devices, with their kind and level, from `GetManagedObjects`.
pub fn parse_devices(objects: &Objects) -> Vec<Device> {
    // Connected devices, keyed by object path.
    let mut devices: BTreeMap<&str, Device> = BTreeMap::new();
    for (path, interfaces) in objects {
        let Some(device) = interfaces.get(DEVICE_IFACE) else {
            continue;
        };
        if device.get("Connected") != Some(&Prop::Bool(true)) || !paired(device) {
            continue;
        }
        let address = str_prop(device, "Address");
        let name = str_prop(device, "Alias")
            .or_else(|| str_prop(device, "Name"))
            .or(address)
            .unwrap_or(path);
        let id = address.map_or_else(|| path.clone(), str::to_ascii_uppercase);
        let battery = interfaces
            .get(BATTERY_IFACE)
            .and_then(|b| byte_prop(b, "Percentage"));
        devices.insert(
            path,
            Device::new(id, name, battery, SOURCE).kinds(kinds_of(device)),
        );
    }

    // Component batteries: `Battery1` on an object of its own, linked to its device
    // by the `Device` property (or, failing that, by being a child path).
    for (path, interfaces) in objects {
        if interfaces.contains_key(DEVICE_IFACE) {
            continue;
        }
        let Some(battery) = interfaces.get(BATTERY_IFACE) else {
            continue;
        };
        let Some(level) = byte_prop(battery, "Percentage") else {
            continue;
        };
        let parent = match battery.get("Device") {
            Some(Prop::Path(device)) => device.as_str(),
            _ => path.rsplit_once('/').map_or("", |(parent, _)| parent),
        };
        if let Some(device) = devices.get_mut(parent) {
            let name = str_prop(battery, "Identifier")
                .map(component_name)
                .unwrap_or_else(|| component_name(path.rsplit('/').next().unwrap_or(path)));
            device.components.insert(name, level);
        }
    }

    devices.into_values().collect()
}

/// Whether the device is paired, bonded or cable-paired, when BlueZ says any of these
/// (`Bonded` exists since BlueZ 5.65; `CablePairing` covers controllers paired over
/// USB, which are never `Paired`). A device none of them is true for only connected
/// for a moment, as LE devices nearby do; Windows and macOS don't list those either.
fn paired(device: &Props) -> bool {
    let flags: Vec<bool> = ["Paired", "Bonded", "CablePairing"]
        .iter()
        .filter_map(|key| match device.get(*key) {
            Some(Prop::Bool(flag)) => Some(*flag),
            _ => None,
        })
        .collect();
    flags.is_empty() || flags.contains(&true)
}

/// What the device is: its appearance (LE), then its Class of Device (classic), then
/// BlueZ's icon name, then what its service UUIDs hint at.
fn kinds_of(device: &Props) -> Vec<Kind> {
    if let Some(Prop::U16(appearance)) = device.get("Appearance")
        && let Some(kind) = kind_from_appearance(*appearance)
    {
        return vec![kind];
    }
    if let Some(Prop::U32(class)) = device.get("Class") {
        let kinds = kinds_from_cod(*class);
        if !kinds.is_empty() {
            return kinds;
        }
    }
    if let Some(kind) = str_prop(device, "Icon").and_then(kind_from_label) {
        return vec![kind];
    }
    let uuids: Vec<u16> = match device.get("UUIDs") {
        Some(Prop::Strs(uuids)) => uuids.iter().filter_map(|uuid| uuid16(uuid)).collect(),
        _ => Vec::new(),
    };
    kind_from_uuids(&uuids).into_iter().collect()
}

/// A level the kernel reads for a Bluetooth HID device: the power_supply of its HID
/// device, and the address in its `HID_UNIQ`, normalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelBattery {
    pub address: String,
    pub power: PowerSupply,
}

/// The addresses of the rows BlueZ gives no level: the only ones the kernel's
/// batteries are read for, since reading one may ask the device.
pub fn without_level(devices: &[Device]) -> HashSet<String> {
    devices
        .iter()
        .filter(|d| d.battery.is_none() && d.coarse.is_none() && d.components.is_empty())
        .map(|d| d.id.clone())
        .collect()
}

/// Gives each row without a level the kernel's, matched by address. A power_supply
/// that says its device is off (`online` = 0) gives none.
pub fn attach_kernel_batteries(devices: &mut [Device], batteries: &[KernelBattery]) {
    let needing = without_level(devices);
    for battery in batteries {
        if battery.power.online == Some(false) || !needing.contains(&battery.address) {
            continue;
        }
        let Some(device) = devices.iter_mut().find(|d| d.id == battery.address) else {
            continue;
        };
        if device.battery.is_some() || device.coarse.is_some() {
            continue; // an earlier HID device of the same address gave one
        }
        let (level, coarse) = battery.power.level();
        device.battery = level;
        device.coarse = coarse;
        device.charge = battery.power.charge();
    }
}

/// The batteries the kernel reads for the Bluetooth HID devices under `hid_devices`
/// (`/sys/bus/hid/devices`) whose address is `wanted`, with the reads that failed for
/// the log. Only `HID_UNIQ` is read before the address is known.
#[cfg(any(target_os = "linux", test))]
pub fn kernel_batteries(
    hid_devices: &std::path::Path,
    wanted: &HashSet<String>,
) -> (Vec<KernelBattery>, Vec<String>) {
    use super::normalize_mac;
    use super::sysfs::{folders, is_hid_device, power_supply, uevent};

    let mut problems = Vec::new();
    let mut batteries = Vec::new();
    if wanted.is_empty() {
        return (batteries, problems);
    }
    for (name, folder) in folders(hid_devices, &mut problems) {
        if !is_hid_device(&name, "0005") {
            continue;
        }
        let address = uevent(&folder, &["HID_UNIQ"], &mut problems)
            .and_then(|values| values.into_iter().next().flatten())
            .and_then(|uniq| normalize_mac(&uniq));
        let Some(address) = address.filter(|address| wanted.contains(address)) else {
            continue;
        };
        if let Some(power) = power_supply(&folder, &mut problems) {
            batteries.push(KernelBattery { address, power });
        }
    }
    (batteries, problems)
}

/// "left" → "Left", "battery_case" → "Case": readable and matching the `Case`
/// component the alert rules ignore.
fn component_name(raw: &str) -> String {
    let raw = raw.strip_prefix("battery_").unwrap_or(raw);
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => raw.to_owned(),
    }
}

/// The signals we subscribe to, reduced to what decides whether to re-read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    PropertiesChanged {
        interface: String,
        changed: Vec<String>,
        invalidated: Vec<String>,
    },
    InterfacesAdded(Vec<String>),
    InterfacesRemoved(Vec<String>),
    /// `NameOwnerChanged` for `org.bluez`: BlueZ started, stopped or restarted.
    BluezOwnerChanged,
}

/// Device properties whose change alters what we show. An LE device's appearance
/// arrives after it connects, and a device that connects first may pair a moment
/// later: neither waits for the next poll. None of these change while idle; RSSI,
/// which does, is never here.
const DEVICE_PROPS: &[&str] = &[
    "Connected",
    "Alias",
    "Name",
    "Icon",
    "Class",
    "Appearance",
    "Paired",
    "Bonded",
    "CablePairing",
    "UUIDs",
];

pub fn triggers_reread(signal: &Signal) -> bool {
    let relevant_iface = |iface: &String| iface == DEVICE_IFACE || iface == BATTERY_IFACE;
    match signal {
        Signal::PropertiesChanged {
            interface,
            changed,
            invalidated,
        } => {
            interface == BATTERY_IFACE
                || (interface == DEVICE_IFACE
                    && changed
                        .iter()
                        .chain(invalidated)
                        .any(|p| DEVICE_PROPS.contains(&p.as_str())))
        }
        Signal::InterfacesAdded(ifaces) | Signal::InterfacesRemoved(ifaces) => {
            ifaces.iter().any(relevant_iface)
        }
        Signal::BluezOwnerChanged => true,
    }
}

#[cfg(target_os = "linux")]
pub use dbus::BluezBackend;

#[cfg(target_os = "linux")]
mod dbus {
    use std::sync::{Mutex, PoisonError};
    use std::time::Duration;

    use futures_util::StreamExt;
    use tokio::sync::mpsc;
    use zbus::message::Type as MessageType;
    use zbus::zvariant::{OwnedValue, Value};
    use zbus::{Connection, MatchRule, Message, MessageStream, fdo};

    use super::{
        BATTERY_IFACE, DEVICE_IFACE, NOT_AVAILABLE, Objects, Prop, Signal, attach_kernel_batteries,
        kernel_batteries, parse_devices, triggers_reread, without_level,
    };
    use crate::backends::{Backend, ReadRequest, SourceRead, note_once};
    use crate::model::Device;

    const BLUEZ: &str = "org.bluez";
    /// Where sysfs lists HID devices, Bluetooth ones included.
    const HID_DEVICES: &str = "/sys/bus/hid/devices";
    /// How long to collect a burst of signals before re-reading.
    const DEBOUNCE: Duration = Duration::from_millis(500);
    /// Wait before trying to subscribe again after the bus or BlueZ went away.
    const RESUBSCRIBE_AFTER: Duration = Duration::from_secs(60);

    pub struct BluezBackend {
        /// Reused between reads; dropped after an error so the next read reconnects.
        connection: Mutex<Option<Connection>>,
    }

    impl BluezBackend {
        pub fn new() -> Self {
            Self {
                connection: Mutex::new(None),
            }
        }

        async fn connection(&self) -> anyhow::Result<Connection> {
            let cached = self
                .connection
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(connection) = cached {
                return Ok(connection);
            }
            let connection = Connection::system()
                .await
                .map_err(|e| anyhow::anyhow!("Can't reach the system D-Bus: {e}"))?;
            *self
                .connection
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(connection.clone());
            Ok(connection)
        }

        async fn read_async(&self) -> anyhow::Result<Vec<Device>> {
            let connection = self.connection().await?;
            match managed_objects(&connection).await {
                Ok(objects) => Ok(parse_devices(&objects)),
                Err(fdo::Error::ServiceUnknown(_) | fdo::Error::NameHasNoOwner(_)) => {
                    anyhow::bail!(NOT_AVAILABLE)
                }
                Err(e) => {
                    *self
                        .connection
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner) = None;
                    anyhow::bail!("Couldn't read Bluetooth devices: {e}")
                }
            }
        }
    }

    impl Default for BluezBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Backend for BluezBackend {
        fn read(&self, _request: &ReadRequest) -> SourceRead {
            // Runs on its own reader thread (see Sources::read), where blocking on the
            // async runtime and reading sysfs are allowed.
            let mut read: SourceRead = tauri::async_runtime::handle()
                .block_on(self.read_async())
                .into();
            let wanted = without_level(&read.devices);
            let (batteries, problems) =
                kernel_batteries(std::path::Path::new(HID_DEVICES), &wanted);
            for problem in &problems {
                note_once("bluez", problem);
            }
            attach_kernel_batteries(&mut read.devices, &batteries);
            read
        }

        fn subscribe(&self) -> Option<mpsc::Receiver<()>> {
            let (tx, rx) = mpsc::channel(1);
            tauri::async_runtime::spawn(watch(tx));
            Some(rx)
        }
    }

    async fn managed_objects(connection: &Connection) -> fdo::Result<Objects> {
        let proxy = fdo::ObjectManagerProxy::builder(connection)
            .destination(BLUEZ)?
            .path("/")?
            .build()
            .await?;
        let managed = proxy.get_managed_objects().await?;
        // Keep only the two interfaces we read, to avoid copying the rest.
        Ok(managed
            .into_iter()
            .filter_map(|(path, interfaces)| {
                let interfaces: super::Interfaces = interfaces
                    .into_iter()
                    .filter(|(name, _)| {
                        name.as_str() == DEVICE_IFACE || name.as_str() == BATTERY_IFACE
                    })
                    .map(|(name, props)| {
                        let props = props.iter().map(|(k, v)| (k.clone(), prop(v))).collect();
                        (name.to_string(), props)
                    })
                    .collect();
                (!interfaces.is_empty()).then(|| (path.to_string(), interfaces))
            })
            .collect())
    }

    fn prop(value: &OwnedValue) -> Prop {
        match &**value {
            Value::Bool(b) => Prop::Bool(*b),
            Value::U8(n) => Prop::Byte(*n),
            Value::U16(n) => Prop::U16(*n),
            Value::U32(n) => Prop::U32(*n),
            Value::Str(s) => Prop::Str(s.to_string()),
            Value::ObjectPath(p) => Prop::Path(p.to_string()),
            Value::Array(items) => Prop::Strs(
                items
                    .inner()
                    .iter()
                    .filter_map(|item| match item {
                        Value::Str(s) => Some(s.to_string()),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => Prop::Other,
        }
    }

    /// Forwards relevant BlueZ signals as re-read requests until the receiver is
    /// gone. If the bus or BlueZ isn't there, retries later; polling covers the gap.
    async fn watch(tx: mpsc::Sender<()>) {
        loop {
            if let Err(e) = watch_once(&tx).await {
                eprintln!("bluez: no change events ({e}); polling until it's back");
            }
            if tx.is_closed() {
                return;
            }
            tokio::time::sleep(RESUBSCRIBE_AFTER).await;
        }
    }

    async fn watch_once(tx: &mpsc::Sender<()>) -> zbus::Result<()> {
        let connection = Connection::system().await?;
        let rules = [
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .sender(BLUEZ)?
                .interface("org.freedesktop.DBus.Properties")?
                .member("PropertiesChanged")?
                .path_namespace("/org/bluez")?
                .build(),
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .sender(BLUEZ)?
                .interface("org.freedesktop.DBus.ObjectManager")?
                .path("/")?
                .build(),
            MatchRule::builder()
                .msg_type(MessageType::Signal)
                .sender("org.freedesktop.DBus")?
                .interface("org.freedesktop.DBus")?
                .member("NameOwnerChanged")?
                .arg(0, BLUEZ)?
                .build(),
        ];
        let mut streams = Vec::with_capacity(rules.len());
        for rule in rules {
            streams.push(MessageStream::for_match_rule(rule, &connection, Some(64)).await?);
        }
        let mut signals = futures_util::stream::select_all(streams);

        while let Some(message) = signals.next().await {
            let Ok(message) = message else { continue };
            if !signal_of(&message).is_some_and(|s| triggers_reread(&s)) {
                continue;
            }
            // Swallow the rest of the burst, then ask for one re-read.
            let deadline = tokio::time::Instant::now() + DEBOUNCE;
            while let Ok(Some(_)) = tokio::time::timeout_at(deadline, signals.next()).await {}
            if let Err(mpsc::error::TrySendError::Closed(())) = tx.try_send(()) {
                return Ok(());
            }
        }
        Ok(()) // the bus connection ended; `watch` reconnects
    }

    /// Decodes the signals we subscribed to; `None` for anything unexpected.
    fn signal_of(message: &Message) -> Option<Signal> {
        let header = message.header();
        let body = message.body();
        match header.member()?.as_str() {
            "PropertiesChanged" => {
                let (interface, changed, invalidated): (
                    String,
                    std::collections::HashMap<String, OwnedValue>,
                    Vec<String>,
                ) = body.deserialize().ok()?;
                Some(Signal::PropertiesChanged {
                    interface,
                    changed: changed.into_keys().collect(),
                    invalidated,
                })
            }
            "InterfacesAdded" => {
                let (_path, interfaces): (
                    zbus::zvariant::OwnedObjectPath,
                    std::collections::HashMap<
                        String,
                        std::collections::HashMap<String, OwnedValue>,
                    >,
                ) = body.deserialize().ok()?;
                Some(Signal::InterfacesAdded(interfaces.into_keys().collect()))
            }
            "InterfacesRemoved" => {
                let (_path, interfaces): (zbus::zvariant::OwnedObjectPath, Vec<String>) =
                    body.deserialize().ok()?;
                Some(Signal::InterfacesRemoved(interfaces))
            }
            "NameOwnerChanged" => Some(Signal::BluezOwnerChanged),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds `GetManagedObjects` fixtures in code.
    #[derive(Default)]
    struct Fixture(Objects);

    impl Fixture {
        fn object(mut self, path: &str, iface: &str, props: &[(&str, Prop)]) -> Self {
            let props = props
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect();
            self.0
                .entry(path.to_owned())
                .or_default()
                .insert(iface.to_owned(), props);
            self
        }

        fn device(self, path: &str, address: &str, alias: &str, connected: bool) -> Self {
            self.object(
                path,
                DEVICE_IFACE,
                &[
                    ("Address", s(address)),
                    ("Alias", s(alias)),
                    ("Name", s("Raw name")),
                    ("Connected", Prop::Bool(connected)),
                    ("Paired", Prop::Bool(true)),
                    ("Class", Prop::Other),
                ],
            )
        }

        fn battery(self, path: &str, percentage: u8) -> Self {
            self.object(
                path,
                BATTERY_IFACE,
                &[("Percentage", Prop::Byte(percentage))],
            )
        }
    }

    fn s(v: &str) -> Prop {
        Prop::Str(v.to_owned())
    }

    const MOUSE: &str = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_01";
    const HEADSET: &str = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_02";

    fn summary(devices: &[Device]) -> Vec<(String, String, Option<u8>)> {
        devices
            .iter()
            .map(|d| (d.id.clone(), d.name.clone(), d.battery))
            .collect()
    }

    #[test]
    fn reads_connected_devices_with_a_battery() {
        let objects = Fixture::default()
            .object(
                "/org/bluez/hci0",
                "org.bluez.Adapter1",
                &[("Powered", Prop::Bool(true))],
            )
            .device(MOUSE, "aa:bb:cc:dd:ee:01", "MX Master", true)
            .battery(MOUSE, 18)
            .0;
        let devices = parse_devices(&objects);
        assert_eq!(
            summary(&devices),
            [("AA:BB:CC:DD:EE:01".into(), "MX Master".into(), Some(18))]
        );
        assert_eq!(devices[0].source, "bluez");
    }

    #[test]
    fn skips_disconnected_devices_and_lists_those_without_a_battery() {
        let objects = Fixture::default()
            .device(MOUSE, "AA:BB:CC:DD:EE:01", "Old mouse", false)
            .battery(MOUSE, 40)
            .device(HEADSET, "AA:BB:CC:DD:EE:02", "Speaker", true)
            .0;
        assert_eq!(
            summary(&parse_devices(&objects)),
            [("AA:BB:CC:DD:EE:02".into(), "Speaker".into(), None)]
        );
    }

    #[test]
    fn devices_that_never_paired_are_skipped() {
        let stranger = |paired: Prop, bonded: Option<Prop>, cable: Option<Prop>| {
            let mut props = vec![
                ("Address", s("AA:BB:CC:DD:EE:03")),
                ("Alias", s("Nearby")),
                ("Connected", Prop::Bool(true)),
                ("Paired", paired),
            ];
            props.extend(bonded.map(|b| ("Bonded", b)));
            props.extend(cable.map(|c| ("CablePairing", c)));
            let objects = Fixture::default().object(MOUSE, DEVICE_IFACE, &props).0;
            parse_devices(&objects).len()
        };
        let (yes, no) = (Prop::Bool(true), Prop::Bool(false));
        assert_eq!(stranger(no.clone(), None, None), 0, "only connected");
        assert_eq!(stranger(no.clone(), Some(no.clone()), Some(no.clone())), 0);
        assert_eq!(stranger(no.clone(), Some(yes.clone()), None), 1, "bonded");
        assert_eq!(stranger(no.clone(), None, Some(yes.clone())), 1, "cable");
        assert_eq!(stranger(yes, Some(no), None), 1, "paired");
        // An old BlueZ that says none of them: connected is enough.
        assert_eq!(stranger(Prop::Other, None, None), 1);
    }

    #[test]
    fn kinds_come_from_appearance_then_class_then_icon_then_uuids() {
        let device = |props: &[(&str, Prop)]| {
            let mut all = vec![
                ("Address", s("AA:BB:CC:DD:EE:01")),
                ("Connected", Prop::Bool(true)),
                ("Paired", Prop::Bool(true)),
            ];
            all.extend(props.iter().cloned());
            let objects = Fixture::default().object(MOUSE, DEVICE_IFACE, &all).0;
            parse_devices(&objects).remove(0).kinds
        };
        let a2dp = || {
            Prop::Strs(vec![
                "0000110b-0000-1000-8000-00805f9b34fb".into(),
                "0000110e-0000-1000-8000-00805f9b34fb".into(),
            ])
        };
        use Kind::*;
        // An LE mouse that also claims a keyboard class: its appearance wins.
        assert_eq!(
            device(&[
                ("Appearance", Prop::U16(0x03C2)),
                ("Class", Prop::U32(0x2540))
            ]),
            [Mouse]
        );
        // An unknown appearance falls through to the class.
        assert_eq!(
            device(&[("Appearance", Prop::U16(0)), ("Class", Prop::U32(0x2540))]),
            [Keyboard]
        );
        assert_eq!(device(&[("Class", Prop::U32(0x2580))]), [Mouse]);
        assert_eq!(device(&[("Class", Prop::U32(0x25C0))]), [Mouse, Keyboard]);
        assert_eq!(
            device(&[("Class", Prop::U32(0)), ("Icon", s("audio-headphones"))]),
            [Headphones]
        );
        assert_eq!(device(&[("Icon", s("input-gaming"))]), [Gamepad]);
        assert_eq!(
            device(&[("Icon", s("unknown")), ("UUIDs", a2dp())]),
            [Audio]
        );
        assert_eq!(device(&[("UUIDs", Prop::Strs(Vec::new()))]), []);
        assert_eq!(device(&[]), []);
    }

    #[test]
    fn missing_connected_property_counts_as_disconnected() {
        let objects = Fixture::default()
            .object(MOUSE, DEVICE_IFACE, &[("Address", s("AA:BB:CC:DD:EE:01"))])
            .battery(MOUSE, 40)
            .0;
        assert!(parse_devices(&objects).is_empty());
    }

    #[test]
    fn name_falls_back_from_alias_to_name_to_address() {
        let no_alias = Fixture::default()
            .object(
                MOUSE,
                DEVICE_IFACE,
                &[
                    ("Address", s("AA:BB:CC:DD:EE:01")),
                    ("Alias", s("  ")),
                    ("Name", s("Keyboard K3")),
                    ("Connected", Prop::Bool(true)),
                ],
            )
            .battery(MOUSE, 50)
            .0;
        assert_eq!(parse_devices(&no_alias)[0].name, "Keyboard K3");

        let address_only = Fixture::default()
            .object(
                MOUSE,
                DEVICE_IFACE,
                &[
                    ("Address", s("AA:BB:CC:DD:EE:01")),
                    ("Connected", Prop::Bool(true)),
                ],
            )
            .battery(MOUSE, 50)
            .0;
        assert_eq!(parse_devices(&address_only)[0].name, "AA:BB:CC:DD:EE:01");
    }

    #[test]
    fn id_falls_back_to_the_object_path() {
        let objects = Fixture::default()
            .object(
                MOUSE,
                DEVICE_IFACE,
                &[("Alias", s("Mouse")), ("Connected", Prop::Bool(true))],
            )
            .battery(MOUSE, 50)
            .0;
        assert_eq!(parse_devices(&objects)[0].id, MOUSE);
    }

    #[test]
    fn odd_battery_values_are_handled() {
        let objects = Fixture::default()
            .device(MOUSE, "AA:BB:CC:DD:EE:01", "Mouse", true)
            .battery(MOUSE, 250) // out of range: clamped
            .device(HEADSET, "AA:BB:CC:DD:EE:02", "Headset", true)
            .object(HEADSET, BATTERY_IFACE, &[("Percentage", Prop::Other)]) // wrong type
            .0;
        assert_eq!(
            summary(&parse_devices(&objects)),
            [
                ("AA:BB:CC:DD:EE:01".into(), "Mouse".into(), Some(100)),
                ("AA:BB:CC:DD:EE:02".into(), "Headset".into(), None),
            ]
        );
    }

    fn kernel(address: &str, online: Option<bool>, capacity: Option<u8>) -> KernelBattery {
        KernelBattery {
            address: address.into(),
            power: PowerSupply {
                online,
                capacity,
                ..PowerSupply::default()
            },
        }
    }

    #[test]
    fn the_kernels_battery_brings_its_charge() {
        let mut devices = vec![Device::new("AA:BB:CC:DD:EE:01", "Controller", None, SOURCE)];
        let battery = KernelBattery {
            address: "AA:BB:CC:DD:EE:01".into(),
            power: PowerSupply {
                capacity: Some(60),
                status: Some("Charging".into()),
                ..PowerSupply::default()
            },
        };
        attach_kernel_batteries(&mut devices, &[battery]);
        assert_eq!(devices[0].battery, Some(60));
        assert_eq!(devices[0].charge, Some(crate::model::Charge::Charging));
    }

    #[test]
    fn the_kernels_battery_fills_in_where_bluez_has_none() {
        let mut devices = vec![
            Device::new("AA:BB:CC:DD:EE:01", "Controller", None, SOURCE),
            Device::new("AA:BB:CC:DD:EE:02", "Mouse", Some(40), SOURCE),
            Device::new("AA:BB:CC:DD:EE:03", "Magic Keyboard", None, SOURCE),
            Device::new("AA:BB:CC:DD:EE:04", "Off", None, SOURCE),
        ];
        assert_eq!(
            without_level(&devices),
            HashSet::from([
                "AA:BB:CC:DD:EE:01".to_owned(),
                "AA:BB:CC:DD:EE:03".into(),
                "AA:BB:CC:DD:EE:04".into()
            ])
        );
        let words = KernelBattery {
            address: "AA:BB:CC:DD:EE:03".into(),
            power: PowerSupply {
                level: Some("Low".into()),
                ..PowerSupply::default()
            },
        };
        attach_kernel_batteries(
            &mut devices,
            &[
                kernel("AA:BB:CC:DD:EE:01", Some(true), Some(55)),
                // A second HID device of the same controller: the first one wins.
                kernel("AA:BB:CC:DD:EE:01", None, Some(90)),
                // BlueZ's level wins.
                kernel("AA:BB:CC:DD:EE:02", None, Some(10)),
                words,
                kernel("AA:BB:CC:DD:EE:04", Some(false), Some(70)),
                kernel("AA:BB:CC:DD:EE:99", None, Some(5)),
            ],
        );
        let levels: Vec<_> = devices.iter().map(|d| (d.battery, d.coarse)).collect();
        assert_eq!(
            levels,
            [
                (Some(55), None),
                (Some(40), None),
                (None, Some(crate::model::Coarse::Low)),
                (None, None),
            ]
        );
    }

    #[test]
    fn kernel_batteries_are_read_for_the_wanted_bluetooth_hid_devices() {
        use crate::backends::sysfs::Fixture;
        let uevent = |uniq: &str| {
            format!("HID_ID=0005:0000054C:00000CE6\nHID_NAME=Controller\nHID_UNIQ={uniq}\n")
        };
        let (controller, other, usb) = (
            uevent("aa:bb:cc:dd:ee:01"),
            uevent("aa:bb:cc:dd:ee:02"),
            uevent("aa:bb:cc:dd:ee:03"),
        );
        let sysfs = Fixture::files(
            "bt-hid",
            &[
                ("0005:054C:0CE6.0001/uevent", controller.as_bytes()),
                (
                    "0005:054C:0CE6.0001/power_supply/ps-controller-battery-x/capacity",
                    b"64\n",
                ),
                (
                    "0005:054C:0CE6.0001/power_supply/ps-controller-battery-x/online",
                    b"1\n",
                ),
                // Not wanted: BlueZ gave it a level.
                ("0005:05AC:0267.0002/uevent", other.as_bytes()),
                ("0005:05AC:0267.0002/power_supply/b/capacity", b"20\n"),
                // On USB, not Bluetooth.
                ("0003:054C:0CE6.0003/uevent", usb.as_bytes()),
                ("0003:054C:0CE6.0003/power_supply/c/capacity", b"30\n"),
                // No uevent, no address.
                ("0005:054C:0CE6.0004/power_supply/d/capacity", b"40\n"),
            ],
        );
        let wanted = HashSet::from(["AA:BB:CC:DD:EE:01".to_owned(), "AA:BB:CC:DD:EE:03".into()]);
        let (batteries, problems) = kernel_batteries(&sysfs.0, &wanted);
        assert_eq!(
            batteries,
            [kernel("AA:BB:CC:DD:EE:01", Some(true), Some(64))]
        );
        assert!(problems.is_empty(), "{problems:?}");
        // Nothing wanted: nothing read.
        assert_eq!(
            kernel_batteries(&sysfs.0, &HashSet::new()),
            (vec![], vec![])
        );
        // No sysfs (another OS, a container): nothing, quietly.
        let gone = sysfs.0.join("gone");
        assert_eq!(kernel_batteries(&gone, &wanted), (vec![], vec![]));
    }

    #[test]
    fn component_batteries_become_components() {
        let objects = Fixture::default()
            .device(HEADSET, "AA:BB:CC:DD:EE:02", "Earbuds", true)
            .object(
                &format!("{HEADSET}/battery_left"),
                BATTERY_IFACE,
                &[
                    ("Percentage", Prop::Byte(26)),
                    ("Device", Prop::Path(HEADSET.into())),
                    ("Identifier", s("left")),
                ],
            )
            .object(
                &format!("{HEADSET}/battery_right"),
                BATTERY_IFACE,
                &[
                    ("Percentage", Prop::Byte(22)),
                    ("Device", Prop::Path(HEADSET.into())),
                ],
            )
            // No Device property: linked through its parent path.
            .object(
                &format!("{HEADSET}/battery_case"),
                BATTERY_IFACE,
                &[("Percentage", Prop::Byte(60))],
            )
            .0;
        let devices = parse_devices(&objects);
        assert_eq!(devices.len(), 1);
        let buds = &devices[0];
        assert_eq!(buds.battery, None);
        let components: Vec<_> = buds
            .components
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        assert_eq!(components, [("Case", 60), ("Left", 26), ("Right", 22)]);
        assert_eq!(buds.effective_battery(), Some(22)); // the case is ignored
    }

    #[test]
    fn components_of_disconnected_devices_are_ignored() {
        let objects = Fixture::default()
            .device(HEADSET, "AA:BB:CC:DD:EE:02", "Earbuds", false)
            .object(
                &format!("{HEADSET}/battery_left"),
                BATTERY_IFACE,
                &[
                    ("Percentage", Prop::Byte(26)),
                    ("Device", Prop::Path(HEADSET.into())),
                ],
            )
            .0;
        assert!(parse_devices(&objects).is_empty());
    }

    #[test]
    fn component_names_are_readable() {
        assert_eq!(component_name("left"), "Left");
        assert_eq!(component_name("battery_case"), "Case");
        assert_eq!(component_name("Right"), "Right");
        assert_eq!(component_name(""), "");
    }

    fn changed(interface: &str, props: &[&str]) -> Signal {
        Signal::PropertiesChanged {
            interface: interface.into(),
            changed: props.iter().map(|p| (*p).to_owned()).collect(),
            invalidated: vec![],
        }
    }

    #[test]
    fn battery_and_connection_changes_trigger_a_read() {
        assert!(triggers_reread(&changed(BATTERY_IFACE, &["Percentage"])));
        assert!(triggers_reread(&changed(DEVICE_IFACE, &["Connected"])));
        assert!(triggers_reread(&changed(DEVICE_IFACE, &["Alias"])));
        assert!(triggers_reread(&Signal::PropertiesChanged {
            interface: DEVICE_IFACE.into(),
            changed: vec![],
            invalidated: vec!["Connected".into()],
        }));
        assert!(triggers_reread(&Signal::BluezOwnerChanged));
    }

    #[test]
    fn noise_does_not_trigger_a_read() {
        assert!(!triggers_reread(&changed(
            DEVICE_IFACE,
            &["RSSI", "ManufacturerData"]
        )));
        assert!(!triggers_reread(&changed(
            "org.bluez.Adapter1",
            &["Discovering"]
        )));
        assert!(!triggers_reread(&changed(
            "org.bluez.MediaTransport1",
            &["Volume"]
        )));
    }

    #[test]
    fn interfaces_added_or_removed_trigger_only_for_ours() {
        let ifaces = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(triggers_reread(&Signal::InterfacesAdded(ifaces(&[
            "org.freedesktop.DBus.Properties",
            BATTERY_IFACE
        ]))));
        assert!(triggers_reread(&Signal::InterfacesRemoved(ifaces(&[
            DEVICE_IFACE
        ]))));
        assert!(!triggers_reread(&Signal::InterfacesAdded(ifaces(&[
            "org.bluez.MediaControl1"
        ]))));
    }
}
