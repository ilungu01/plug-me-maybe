//! Linux: BlueZ over D-Bus (system bus, `org.bluez`).
//!
//! - **Read:** `ObjectManager.GetManagedObjects` on `/`. Devices with
//!   `org.bluez.Device1` (`Connected == true`) and a `org.bluez.Battery1` level.
//!   BlueZ can also publish per-component batteries (e.g. left/right earbud) as
//!   separate `Battery1` objects linked to their device; those become components.
//! - **Events:** `InterfacesAdded`/`InterfacesRemoved`, `PropertiesChanged` under
//!   `/org/bluez`, and BlueZ (re)starting. A relevant signal triggers a re-read after
//!   500 ms, so a burst of signals costs one read. The service's interval poll stays
//!   as a safety net.
//!
//! The parsing below is pure and compiled on every OS so it is tested everywhere;
//! only the D-Bus I/O at the bottom is Linux-only.

use std::collections::BTreeMap;

use crate::model::Device;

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
    Str(String),
    Path(String),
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

/// Connected devices that report a battery level, from `GetManagedObjects`.
pub fn parse_devices(objects: &Objects) -> Vec<Device> {
    // Connected devices, keyed by object path.
    let mut devices: BTreeMap<&str, Device> = BTreeMap::new();
    for (path, interfaces) in objects {
        let Some(device) = interfaces.get(DEVICE_IFACE) else {
            continue;
        };
        if device.get("Connected") != Some(&Prop::Bool(true)) {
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
        devices.insert(path, Device::new(id, name, battery, SOURCE));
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

    devices
        .into_values()
        .filter(|d| d.battery.is_some() || !d.components.is_empty())
        .collect()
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

/// Device properties whose change alters what we show.
const DEVICE_PROPS: &[&str] = &["Connected", "Alias"];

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
        BATTERY_IFACE, DEVICE_IFACE, NOT_AVAILABLE, Objects, Prop, Signal, parse_devices,
        triggers_reread,
    };
    use crate::backends::{Backend, ReadRequest, SourceRead};
    use crate::model::Device;

    const BLUEZ: &str = "org.bluez";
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
            // async runtime is allowed.
            tauri::async_runtime::handle()
                .block_on(self.read_async())
                .into()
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
            Value::Str(s) => Prop::Str(s.to_string()),
            Value::ObjectPath(p) => Prop::Path(p.to_string()),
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
    fn skips_disconnected_devices_and_devices_without_battery() {
        let objects = Fixture::default()
            .device(MOUSE, "AA:BB:CC:DD:EE:01", "Old mouse", false)
            .battery(MOUSE, 40)
            .device(HEADSET, "AA:BB:CC:DD:EE:02", "Speaker", true)
            .0;
        assert!(parse_devices(&objects).is_empty());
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
            [("AA:BB:CC:DD:EE:01".into(), "Mouse".into(), Some(100))]
        );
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
