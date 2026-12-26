//! Windows: the connected Bluetooth devices Settings → Bluetooth lists, with the
//! battery level Windows itself shows there (PLAN §4.3).
//!
//! - **Devices and levels:** present Bluetooth device nodes (enumerators `BTHENUM`,
//!   `BTHLE`, `BTHLEDEVICE`), with the device property `DEVPKEY_Bluetooth_Battery`
//!   (BYTE) where there is one. One physical device has several nodes (hands-free,
//!   audio, LE services…); they are merged by the MAC address in their instance IDs,
//!   keeping the lowest level.
//! - **Connected or not:** a paired device keeps its nodes while it is away, and the
//!   battery property keeps its last value, so devices are checked against the paired
//!   Bluetooth *association endpoints* (`System.Devices.Aep.IsConnected`), the objects
//!   Settings lists. A device with a level is hidden only when its endpoint says it
//!   isn't connected; a device without one is listed only when its endpoint says it
//!   is. The endpoints also carry the device's display name, including a rename in
//!   Settings.
//! - **Kind:** the endpoint's GAP appearance (LE), then its Class of Device
//!   (`Cod.Major`, `Cod.Minor`), then the device node's `DEVPKEY_Bluetooth_ClassOfDevice`.
//! - **When the endpoints can't be read:** each node's device container answers
//!   instead (`DEVPKEY_DeviceContainer_IsConnected`); failing that, only devices with a
//!   level are listed, and the reading says it couldn't tell.
//!
//! How they're read:
//! - **Nodes:** the Configuration Manager (CfgMgr32), the long-standing device API:
//!   device IDs per enumerator, located (which skips devices that aren't present), then
//!   their name, level and class.
//! - **Connection state:** `DevGetObjects` (Windows 10 1809+) on the endpoints, one query
//!   per protocol. Only paired endpoints are queried, which never starts a Bluetooth scan.
//!   If asking for the class and appearance makes a query fail, it is asked again
//!   without them.
//!
//! The first version read the nodes with one filtered `DevGetObjects` query too. On a
//! real Windows machine that query failed with `E_INVALIDARG`, for a reason not pinned
//! down; see docs/DECISIONS.md, "Fix: the Windows Bluetooth read failed". There are no
//! change events: a read takes milliseconds, so the interval poll is enough.
//!
//! Problems are also written to the diagnostics log, as `bluetooth:` lines (see
//! `backends/win32.rs`, which has the CfgMgr32 and `DevGetObjects` helpers too). The
//! HyperX mouse on its dongle is a source of its own (`backends/usb/hedgehog.rs`).
//!
//! The parsing below is pure and compiled on every OS so it is tested everywhere;
//! only the FFI at the bottom is Windows-only.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::kind::{kind_from_appearance, kinds_from_cod};
use super::normalize_mac;
use crate::model::{Device, Kind};

pub const SOURCE: &str = "windows";

/// Device-node enumerators that belong to Bluetooth devices.
const ENUMERATORS: &[&str] = &["BTHENUM", "BTHLE", "BTHLEDEVICE"];

/// A Bluetooth device node: one per profile or service of a device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Node {
    pub instance_id: String,
    pub name: Option<String>,
    pub battery: Option<u8>,
    /// `DEVPKEY_Bluetooth_ClassOfDevice`, which a classic device's own node has.
    pub cod: Option<u32>,
    /// The node's device container, read only when the endpoints couldn't be.
    pub container: Option<u128>,
}

/// A paired Bluetooth association endpoint: a device as Settings → Bluetooth lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Endpoint {
    /// Normalized `AA:BB:CC:DD:EE:FF`.
    pub address: String,
    pub name: Option<String>,
    /// `System.Devices.Aep.IsConnected`; `None` when the endpoint doesn't say.
    pub connected: Option<bool>,
    /// The Class of Device, from `Cod.Major` and `Cod.Minor` ([`class_of_device`]).
    pub cod: Option<u32>,
    /// The GAP appearance (`Bluetooth.Le.Appearance`).
    pub appearance: Option<u16>,
}

/// What says which devices are connected.
#[derive(Debug, Clone, Copy)]
pub enum Connections<'a> {
    /// The paired endpoints: the normal case.
    Endpoints(&'a [Endpoint]),
    /// The endpoints couldn't be read: whether each device container is connected,
    /// by container ID.
    Containers(&'a HashMap<u128, bool>),
    /// Neither could be read.
    Unknown,
}

/// The `DEVPROP_TYPE_*` numbers of the integer types (`devpropdef.h`); the FFI checks
/// them against windows-sys.
pub mod prop_type {
    pub const EMPTY: u32 = 0;
    pub const SBYTE: u32 = 2;
    pub const BYTE: u32 = 3;
    pub const INT16: u32 = 4;
    pub const UINT16: u32 = 5;
    pub const INT32: u32 = 6;
    pub const UINT32: u32 = 7;
}

/// A property of any integer type, as an unsigned number (little-endian, as Windows
/// stores it); `None` when it is empty, negative, too short or not an integer. The
/// class keys are documented without a type, so none is assumed.
pub fn int_value(kind: u32, bytes: &[u8]) -> Option<u32> {
    use prop_type::{BYTE, INT16, INT32, SBYTE, UINT16, UINT32};
    let array = |n: usize| bytes.get(..n);
    Some(match kind {
        BYTE => u32::from(*bytes.first()?),
        SBYTE => u32::try_from(i8::from_le_bytes([*bytes.first()?])).ok()?,
        UINT16 => u32::from(u16::from_le_bytes(array(2)?.try_into().ok()?)),
        INT16 => u32::try_from(i16::from_le_bytes(array(2)?.try_into().ok()?)).ok()?,
        UINT32 => u32::from_le_bytes(array(4)?.try_into().ok()?),
        INT32 => u32::try_from(i32::from_le_bytes(array(4)?.try_into().ok()?)).ok()?,
        _ => return None,
    })
}

/// How a raw property reads in the log: its type number and value, never a device's
/// name or address.
pub fn describe_int(raw: Option<(u32, &[u8])>) -> String {
    match raw {
        None => "missing".to_owned(),
        Some((prop_type::EMPTY, _)) => "empty".to_owned(),
        Some((kind, bytes)) => match int_value(kind, bytes) {
            Some(value) => format!("{value:#x} (type {kind})"),
            None => format!("not a number (type {kind}, {} bytes)", bytes.len()),
        },
    }
}

/// The Class of Device from the endpoint's major class (5 bits) and minor class
/// (6 bits), laid out as the Bluetooth spec has it: major in bits 12–8, minor in bits
/// 7–2. No major class, no class.
pub fn class_of_device(major: Option<u32>, minor: Option<u32>) -> Option<u32> {
    Some(((major? & 0x1F) << 8) | ((minor.unwrap_or(0) & 0x3F) << 2))
}

/// A `DEVPROP_TYPE_GUID` value: `Data1`, `Data2` and `Data3` little-endian, then the
/// eight bytes of `Data4`; as `GUID::from_u128` lays it out.
pub fn guid(bytes: &[u8]) -> Option<u128> {
    let bytes: &[u8; 16] = bytes.get(..16)?.try_into().ok()?;
    let data1 = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let data2 = u16::from_le_bytes([bytes[4], bytes[5]]);
    let data3 = u16::from_le_bytes([bytes[6], bytes[7]]);
    let mut data4 = [0u8; 8];
    data4.copy_from_slice(&bytes[8..]);
    Some(
        u128::from(data1) << 96
            | u128::from(data2) << 80
            | u128::from(data3) << 64
            | u128::from(u64::from_be_bytes(data4)),
    )
}

/// A GUID written out (`{8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}`, braces optional, case
/// ignored), as a device container's object ID is; laid out as [`guid`] does.
pub fn guid_from_text(text: &str) -> Option<u128> {
    let text = text.trim();
    let text = text
        .strip_prefix('{')
        .and_then(|t| t.strip_suffix('}'))
        .unwrap_or(text);
    let groups: Vec<&str> = text.split('-').collect();
    let lengths: Vec<usize> = groups.iter().map(|g| g.len()).collect();
    if lengths != [8, 4, 4, 4, 12]
        || !groups
            .iter()
            .all(|g| g.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    u128::from_str_radix(&groups.concat(), 16).ok()
}

/// Whether an instance ID belongs to a Bluetooth device node.
pub fn is_bluetooth_node(instance_id: &str) -> bool {
    instance_id.split_once('\\').is_some_and(|(enumerator, _)| {
        ENUMERATORS
            .iter()
            .any(|e| enumerator.eq_ignore_ascii_case(e))
    })
}

/// The device's MAC address from a Bluetooth instance ID, e.g.
/// `BTHENUM\{0000111E-…}_LOCALMFG&0002\7&2A8E1A7B&0&AABBCCDDEEFF_C00000000` or
/// `BTHLE\DEV_AABBCCDDEEFF\8&2B5C0B0&0&AABBCCDDEEFF` → `AA:BB:CC:DD:EE:FF`.
///
/// Takes the last 12-hex-digit token outside `{GUID}`s: the Bluetooth base UUID in
/// service GUIDs ends in `00805F9B34FB`, which is 12 hex digits too. The all-zero
/// address of local services (on the PC's own adapter) is ignored.
pub fn mac_from_instance_id(instance_id: &str) -> Option<String> {
    let mut outside_guids = String::with_capacity(instance_id.len());
    let mut depth = 0u32;
    for c in instance_id.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => outside_guids.push(c),
            _ => {}
        }
    }
    outside_guids
        .rsplit(|c: char| !c.is_ascii_alphanumeric())
        .find(|token| token.len() == 12 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(normalize_mac)
}

/// An endpoint's address: its `DeviceAddress` property, or else the end of its
/// object ID (`Bluetooth#Bluetooth<adapter>-<device>`).
pub fn endpoint_address(device_address: Option<&str>, object_id: &str) -> Option<String> {
    device_address
        .and_then(normalize_mac)
        .or_else(|| object_id.rsplit('-').next().and_then(normalize_mac))
}

/// The strings of a Windows multi-string list (`REG_MULTI_SZ` layout): NUL-separated,
/// ended by an empty string. Anything after the end is ignored.
pub fn split_multi_sz(buffer: &[u16]) -> Vec<String> {
    buffer
        .split(|&unit| unit == 0)
        .take_while(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn non_empty(name: Option<&str>) -> Option<&str> {
    name.map(str::trim).filter(|n| !n.is_empty())
}

/// Merges device nodes into devices and keeps the connected ones.
///
/// - A device with a level is hidden only when Windows says it isn't connected: when
///   the connection state is unknown, or its device has no endpoint, it shows.
/// - A device without a level shows only when Windows says it is connected: every
///   paired device has nodes, connected or not.
///
/// Name: the endpoint's (what Settings shows), else the shortest node name (the
/// device node "WH-1000XM4" rather than "WH-1000XM4 Hands-Free AG"), else the MAC.
pub fn merge(nodes: &[Node], connections: Connections) -> Vec<Device> {
    #[derive(Default)]
    struct Merged<'a> {
        name: Option<&'a str>,
        battery: Option<u8>,
        cod: Option<u32>,
        /// What the device containers of its nodes say.
        connected: Option<bool>,
    }

    let containers = match connections {
        Connections::Containers(containers) => Some(containers),
        _ => None,
    };
    let mut by_mac: BTreeMap<String, Merged> = BTreeMap::new();
    for node in nodes {
        if !is_bluetooth_node(&node.instance_id) {
            continue;
        }
        let Some(mac) = mac_from_instance_id(&node.instance_id) else {
            continue;
        };
        let merged = by_mac.entry(mac).or_default();
        if let Some(level) = node.battery.map(|b| b.min(100)) {
            merged.battery = Some(merged.battery.map_or(level, |old| old.min(level)));
        }
        if let Some(name) = non_empty(node.name.as_deref())
            && merged.name.is_none_or(|old| name.len() < old.len())
        {
            merged.name = Some(name);
        }
        merged.cod = merged.cod.or(node.cod);
        let said = containers
            .zip(node.container)
            .and_then(|(c, id)| c.get(&id).copied());
        if let Some(said) = said {
            merged.connected = Some(merged.connected == Some(true) || said);
        }
    }

    // MAC → what its endpoints say. A dual-mode device has a classic and an LE
    // endpoint with the same address: connected if either is.
    #[derive(Default, Clone, Copy)]
    struct Status<'a> {
        connected: Option<bool>,
        name: Option<&'a str>,
        cod: Option<u32>,
        appearance: Option<u16>,
    }
    let mut status: BTreeMap<&str, Status> = BTreeMap::new();
    if let Connections::Endpoints(endpoints) = connections {
        for endpoint in endpoints {
            let entry = status.entry(endpoint.address.as_str()).or_default();
            if let Some(said) = endpoint.connected {
                entry.connected = Some(entry.connected == Some(true) || said);
            }
            entry.name = entry.name.or(non_empty(endpoint.name.as_deref()));
            entry.cod = entry.cod.or(endpoint.cod);
            entry.appearance = entry.appearance.or(endpoint.appearance);
        }
    }

    by_mac
        .into_iter()
        .filter_map(|(mac, merged)| {
            let endpoint = status.get(mac.as_str()).copied().unwrap_or_default();
            let connected = match connections {
                Connections::Endpoints(_) => endpoint.connected,
                Connections::Containers(_) => merged.connected,
                Connections::Unknown => None,
            };
            let listed = match merged.battery {
                Some(_) => connected != Some(false),
                None => connected == Some(true),
            };
            if !listed {
                return None;
            }
            let name = endpoint.name.or(merged.name).unwrap_or(&mac).to_owned();
            let kinds = kinds_of(endpoint.appearance, &[endpoint.cod, merged.cod]);
            Some(Device::new(mac, name, merged.battery, SOURCE).kinds(kinds))
        })
        .collect()
}

/// What a device is: its appearance, else the first Class of Device that says.
fn kinds_of(appearance: Option<u16>, cods: &[Option<u32>]) -> Vec<Kind> {
    if let Some(kind) = appearance.and_then(kind_from_appearance) {
        return vec![kind];
    }
    cods.iter()
        .flatten()
        .map(|&cod| kinds_from_cod(cod))
        .find(|kinds| !kinds.is_empty())
        .unwrap_or_default()
}

/// A log line, with counts only, when the endpoints were read but none belongs to a
/// device with a level: their addresses should match, so a read went wrong somewhere.
pub fn endpoint_misses(nodes: &[Node], endpoints: &[Endpoint]) -> Option<String> {
    let with_level: BTreeSet<String> = nodes
        .iter()
        .filter(|node| node.battery.is_some() && is_bluetooth_node(&node.instance_id))
        .filter_map(|node| mac_from_instance_id(&node.instance_id))
        .collect();
    let matched = endpoints
        .iter()
        .any(|endpoint| with_level.contains(&endpoint.address));
    (!with_level.is_empty() && !matched).then(|| {
        format!(
            "none of the {} paired endpoints belongs to the {} devices with a level",
            endpoints.len(),
            with_level.len()
        )
    })
}

#[cfg(windows)]
pub use ffi::WindowsBackend;

#[cfg(windows)]
mod ffi {
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};

    use windows_sys::Win32::Devices::DeviceQuery::{
        DevObjectTypeAEP, DevObjectTypeDeviceContainer,
    };
    use windows_sys::Win32::Devices::Properties::{
        DEVPKEY_Device_ContainerId, DEVPKEY_Device_FriendlyName,
        DEVPKEY_DeviceContainer_IsConnected, DEVPKEY_NAME, DEVPROP_BOOLEAN, DEVPROP_TRUE,
        DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_EMPTY, DEVPROP_TYPE_GUID,
        DEVPROP_TYPE_INT16, DEVPROP_TYPE_INT32, DEVPROP_TYPE_SBYTE, DEVPROP_TYPE_STRING,
        DEVPROP_TYPE_UINT16, DEVPROP_TYPE_UINT32,
    };
    use windows_sys::Win32::Foundation::DEVPROPKEY;
    use windows_sys::core::GUID;

    use super::{
        Connections, ENUMERATORS, Endpoint, Node, class_of_device, describe_int, endpoint_address,
        endpoint_misses, guid, guid_from_text, int_value, merge, prop_type,
    };
    use crate::backends::win32::{
        Objects, any_prop, bool_prop, device_ids, devnode_property, devnode_property_any,
        diag_line, equals, key, locate_devnode, object_id, string_prop, text,
    };
    use crate::backends::{Backend, ReadRequest, SourceRead, note_once};

    /// The level shown in Settings → Bluetooth (BYTE, percent).
    const DEVPKEY_BLUETOOTH_BATTERY: DEVPROPKEY = key(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5, 2);
    /// A classic device's Class of Device, on its own node.
    const DEVPKEY_BLUETOOTH_CLASS_OF_DEVICE: DEVPROPKEY =
        key(0x2bd67d8b_8beb_48d5_87e0_6cda3428040a, 10);
    const AEP_IS_CONNECTED: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 7);
    const AEP_DEVICE_ADDRESS: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 12);
    const AEP_IS_PAIRED: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 16);
    const AEP_PROTOCOL_ID: DEVPROPKEY = key(0x3b2ce006_5e61_4fde_bab8_9b8aac9b26df, 5);
    /// `System.Devices.Aep.Bluetooth.Cod.Major` and `.Minor`.
    const AEP_COD_MAJOR: DEVPROPKEY = key(0x5fbd34cd_561a_412e_ba98_478a6b0fef1d, 2);
    const AEP_COD_MINOR: DEVPROPKEY = key(0x5fbd34cd_561a_412e_ba98_478a6b0fef1d, 3);
    /// `System.Devices.Aep.Bluetooth.Le.Appearance`.
    const AEP_LE_APPEARANCE: DEVPROPKEY = key(0x995ef0b0_7eb3_4a8b_b9ce_068bb3f4af69, 1);
    const PROTOCOL_BLUETOOTH: GUID = GUID::from_u128(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974);
    const PROTOCOL_BLUETOOTH_LE: GUID = GUID::from_u128(0xbb7bb05e_5972_42b5_94fc_76eaa7084d49);

    /// What the endpoint queries ask for: the first three always, the class and
    /// appearance unless asking for them fails.
    const ENDPOINT_KEYS: [DEVPROPKEY; 6] = [
        AEP_DEVICE_ADDRESS,
        AEP_IS_CONNECTED,
        DEVPKEY_NAME,
        AEP_COD_MAJOR,
        AEP_COD_MINOR,
        AEP_LE_APPEARANCE,
    ];

    // The pure half decodes integers by these numbers.
    const _: () = assert!(
        prop_type::EMPTY == DEVPROP_TYPE_EMPTY
            && prop_type::SBYTE == DEVPROP_TYPE_SBYTE
            && prop_type::BYTE == DEVPROP_TYPE_BYTE
            && prop_type::INT16 == DEVPROP_TYPE_INT16
            && prop_type::UINT16 == DEVPROP_TYPE_UINT16
            && prop_type::INT32 == DEVPROP_TYPE_INT32
            && prop_type::UINT32 == DEVPROP_TYPE_UINT32
    );

    pub struct WindowsBackend {
        /// The last Bluetooth problem logged, so a lasting one is logged once.
        bluetooth_problem: Mutex<Option<String>>,
    }

    impl WindowsBackend {
        pub fn new() -> Self {
            Self {
                bluetooth_problem: Mutex::new(None),
            }
        }

        /// Logs a Bluetooth problem when it differs from the last one; `None` clears it.
        /// It goes to the diagnostics log the dongle's reads go to, so one file has the
        /// whole picture.
        fn report_bluetooth(&self, problem: Option<String>) {
            let mut last = self
                .bluetooth_problem
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(problem) = &problem
                && last.as_ref() != Some(problem)
            {
                diag_line(&format!("bluetooth: {problem}"));
            }
            *last = problem;
        }
    }

    impl Default for WindowsBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Backend for WindowsBackend {
        fn read(&self, _request: &ReadRequest) -> SourceRead {
            let mut nodes = match read_nodes() {
                Ok(nodes) => nodes,
                Err(e) => {
                    let message = format!("Couldn't read Bluetooth devices from Windows ({e})");
                    self.report_bluetooth(Some(message.clone()));
                    return SourceRead::failed(message);
                }
            };
            let endpoints = read_endpoints();
            let containers = match &endpoints {
                Ok(_) => None,
                Err(_) => Some(read_containers()),
            };
            let mut problems = Vec::new();
            let connections = match (&endpoints, &containers) {
                (Ok(endpoints), _) => {
                    self.report_bluetooth(None);
                    if let Some(line) = endpoint_misses(&nodes, endpoints) {
                        note_once("bluetooth", &line);
                    }
                    Connections::Endpoints(endpoints)
                }
                (Err(e), Some(Ok(containers))) => {
                    self.report_bluetooth(Some(format!(
                        "couldn't read the paired devices ({e}); their device containers \
                         say which are connected"
                    )));
                    for node in &mut nodes {
                        node.container = container_of(&node.instance_id);
                    }
                    Connections::Containers(containers)
                }
                (Err(e), _) => {
                    let e2 = e2_text(containers.as_ref());
                    self.report_bluetooth(Some(format!(
                        "can't tell which devices are connected ({e}; {e2}); listing only \
                         those with a level"
                    )));
                    problems.push("Couldn't tell which Bluetooth devices are connected".to_owned());
                    Connections::Unknown
                }
            };
            SourceRead {
                devices: merge(&nodes, connections),
                problems,
            }
        }
    }

    /// The containers' error, for the log line.
    fn e2_text(containers: Option<&Result<HashMap<u128, bool>, String>>) -> String {
        match containers {
            Some(Err(e)) => e.clone(),
            _ => "not read".to_owned(),
        }
    }

    /// Present Bluetooth device nodes with their name, battery level and class, from
    /// the Configuration Manager. An enumerator that can't be listed is skipped (one
    /// that has never had a device may not exist at all); only all of them failing is
    /// an error.
    fn read_nodes() -> Result<Vec<Node>, String> {
        let mut nodes = Vec::new();
        let mut failures = Vec::new();
        for enumerator in ENUMERATORS {
            match device_ids(enumerator) {
                Ok(ids) => nodes.extend(ids.into_iter().filter_map(present_node)),
                Err(e) => failures.push(format!("{enumerator}: {e}")),
            }
        }
        if failures.len() == ENUMERATORS.len() {
            return Err(failures.join("; "));
        }
        Ok(nodes)
    }

    /// The node, if the device is present.
    fn present_node(instance_id: String) -> Option<Node> {
        let devinst = locate_devnode(&instance_id)?;
        let class = devnode_property_any(devinst, &DEVPKEY_BLUETOOTH_CLASS_OF_DEVICE);
        if let Some((kind, bytes)) = &class {
            note_once(
                "bluetooth",
                &format!(
                    "a device node's class of device: {}",
                    describe_int(Some((*kind, bytes)))
                ),
            );
        }
        Some(Node {
            // DEVPKEY_NAME is the name Device Manager shows; the friendly name is the
            // fallback in case a node doesn't report it.
            name: [DEVPKEY_NAME, DEVPKEY_Device_FriendlyName]
                .iter()
                .find_map(|key| {
                    devnode_property(devinst, key, DEVPROP_TYPE_STRING)
                        .and_then(|bytes| text(&bytes))
                }),
            battery: devnode_property(devinst, &DEVPKEY_BLUETOOTH_BATTERY, DEVPROP_TYPE_BYTE)
                .and_then(|bytes| bytes.first().copied()),
            cod: class.and_then(|(kind, bytes)| int_value(kind, &bytes)),
            container: None,
            instance_id,
        })
    }

    /// The device container the node belongs to.
    fn container_of(instance_id: &str) -> Option<u128> {
        let devinst = locate_devnode(instance_id)?;
        devnode_property(devinst, &DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID)
            .and_then(|bytes| guid(&bytes))
    }

    /// Whether each device container is connected, by container ID: the answer when
    /// the endpoints can't be read. Containers come from the device store, so listing
    /// them never scans.
    fn read_containers() -> Result<HashMap<u128, bool>, String> {
        let objects = Objects::query(
            DevObjectTypeDeviceContainer,
            &[DEVPKEY_DeviceContainer_IsConnected],
            &[],
        )?;
        Ok(objects
            .iter()
            .filter_map(|object| {
                let id = guid_from_text(&object_id(object))?;
                Some((id, bool_prop(object, &DEVPKEY_DeviceContainer_IsConnected)?))
            })
            .collect())
    }

    /// Paired Bluetooth (classic and LE) association endpoints. Paired only: asking
    /// for unpaired ones is what makes Windows scan.
    fn read_endpoints() -> Result<Vec<Endpoint>, String> {
        let mut endpoints = endpoints_of(&PROTOCOL_BLUETOOTH)?;
        endpoints.extend(endpoints_of(&PROTOCOL_BLUETOOTH_LE)?);
        Ok(endpoints)
    }

    /// The paired endpoints of one protocol. A query per protocol, rather than one
    /// query with an OR group, keeps the filter to plain ANDed comparisons. The class
    /// and appearance are only asked for, never filtered on; if asking for them fails,
    /// the query runs again with the first three keys, as the first version had it.
    fn endpoints_of(protocol: &GUID) -> Result<Vec<Endpoint>, String> {
        let paired: DEVPROP_BOOLEAN = DEVPROP_TRUE;
        let filter = [
            equals(AEP_IS_PAIRED, DEVPROP_TYPE_BOOLEAN, &paired),
            equals(AEP_PROTOCOL_ID, DEVPROP_TYPE_GUID, protocol),
        ];
        let objects = match Objects::query(DevObjectTypeAEP, &ENDPOINT_KEYS, &filter) {
            Ok(objects) => objects,
            Err(e) => {
                note_once(
                    "bluetooth",
                    &format!(
                        "couldn't read the paired devices with their class ({e}); reading \
                         them without it"
                    ),
                );
                Objects::query(DevObjectTypeAEP, &ENDPOINT_KEYS[..3], &filter)?
            }
        };
        Ok(objects
            .iter()
            .filter_map(|object| {
                let address = string_prop(object, &AEP_DEVICE_ADDRESS);
                let major = any_prop(object, &AEP_COD_MAJOR);
                let minor = any_prop(object, &AEP_COD_MINOR);
                let appearance = any_prop(object, &AEP_LE_APPEARANCE);
                if major.is_some() || minor.is_some() {
                    note_once(
                        "bluetooth",
                        &format!(
                            "a paired device's class of device: major {}, minor {}",
                            describe_int(major),
                            describe_int(minor)
                        ),
                    );
                }
                let number = |raw: Option<(u32, &[u8])>| raw.and_then(|(k, b)| int_value(k, b));
                Some(Endpoint {
                    address: endpoint_address(address.as_deref(), &object_id(object))?,
                    name: string_prop(object, &DEVPKEY_NAME),
                    connected: bool_prop(object, &AEP_IS_CONNECTED),
                    cod: class_of_device(number(major), number(minor)),
                    appearance: number(appearance).and_then(|a| u16::try_from(a).ok()),
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HFP: &str = r"BTHENUM\{0000111E-0000-1000-8000-00805F9B34FB}_LOCALMFG&0002\7&2A8E1A7B&0&AABBCCDDEE01_C00000000";
    const A2DP: &str = r"BTHENUM\{0000110B-0000-1000-8000-00805F9B34FB}_LOCALMFG&0002\7&2A8E1A7B&0&AABBCCDDEE01_C00000000";
    const DEV: &str = r"BTHENUM\DEV_AABBCCDDEE01\7&1F2E3D4C&0&BLUETOOTHDEVICE_AABBCCDDEE01";
    const LE: &str = r"BTHLE\DEV_D6D4C4A1B2C3\8&2B5C0B0&0&D6D4C4A1B2C3";
    const LE_SERVICE: &str = r"BTHLEDEVICE\{0000180F-0000-1000-8000-00805F9B34FB}_DEV_VID&02046D_PID&B023_REV&0004_D6D4C4A1B2C3\9&1C2A4E2B&0&0016";

    fn node(instance_id: &str, name: &str, battery: Option<u8>) -> Node {
        Node {
            instance_id: instance_id.into(),
            name: Some(name.into()),
            battery,
            ..Node::default()
        }
    }

    fn endpoint(address: &str, name: &str, connected: bool) -> Endpoint {
        Endpoint {
            address: address.into(),
            name: Some(name.into()),
            connected: Some(connected),
            ..Endpoint::default()
        }
    }

    const UNKNOWN: Connections = Connections::Unknown;

    fn summary(devices: &[Device]) -> Vec<(String, String, Option<u8>)> {
        devices
            .iter()
            .map(|d| (d.id.clone(), d.name.clone(), d.battery))
            .collect()
    }

    #[test]
    fn macs_come_from_instance_ids() {
        for id in [HFP, A2DP, DEV] {
            assert_eq!(
                mac_from_instance_id(id).as_deref(),
                Some("AA:BB:CC:DD:EE:01"),
                "{id}"
            );
        }
        for id in [LE, LE_SERVICE] {
            assert_eq!(
                mac_from_instance_id(id).as_deref(),
                Some("D6:D4:C4:A1:B2:C3"),
                "{id}"
            );
        }
    }

    #[test]
    fn guid_digits_and_local_services_are_not_macs() {
        // Only the Bluetooth base UUID has 12 hex digits here.
        assert_eq!(
            mac_from_instance_id(r"BTHENUM\{0000110B-0000-1000-8000-00805F9B34FB}\7&2A8E1A7B&0"),
            None
        );
        // A service of the PC's own adapter.
        assert_eq!(
            mac_from_instance_id(
                r"BTHENUM\{00001105-0000-1000-8000-00805F9B34FB}_LOCALMFG&0000\7&2A8E1A7B&0&000000000000_00000000"
            ),
            None
        );
    }

    #[test]
    fn only_bluetooth_enumerators_count() {
        assert!(is_bluetooth_node(HFP));
        assert!(is_bluetooth_node(LE));
        assert!(is_bluetooth_node(LE_SERVICE));
        assert!(is_bluetooth_node(r"bthenum\dev_aabbccddee01\x"));
        assert!(!is_bluetooth_node(r"USB\VID_046D&PID_C52B\AABBCCDDEE01"));
        assert!(!is_bluetooth_node(
            r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002046D"
        ));
        assert!(!is_bluetooth_node("BTHENUM"));
    }

    #[test]
    fn endpoint_address_falls_back_to_the_object_id() {
        let id = "Bluetooth#Bluetooth00:1a:7d:da:71:13-aa:bb:cc:dd:ee:01";
        assert_eq!(
            endpoint_address(Some("aa:bb:cc:dd:ee:02"), id).as_deref(),
            Some("AA:BB:CC:DD:EE:02")
        );
        assert_eq!(
            endpoint_address(None, id).as_deref(),
            Some("AA:BB:CC:DD:EE:01")
        );
        assert_eq!(
            endpoint_address(Some(""), id).as_deref(),
            Some("AA:BB:CC:DD:EE:01")
        );
        assert_eq!(endpoint_address(None, "something-else"), None);
    }

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn multi_string_lists_split_at_nuls() {
        let list = utf16("BTHENUM\\A\0BTHLE\\DEV_AABBCCDDEEFF\\B\0\0");
        assert_eq!(
            split_multi_sz(&list),
            ["BTHENUM\\A", "BTHLE\\DEV_AABBCCDDEEFF\\B"]
        );
        // Anything after the terminating empty string is ignored.
        assert_eq!(split_multi_sz(&utf16("A\0\0junk\0\0")), ["A"]);
    }

    #[test]
    fn empty_multi_string_lists_have_no_entries() {
        assert!(split_multi_sz(&[0]).is_empty());
        assert!(split_multi_sz(&[]).is_empty());
        // A list missing its final terminator still yields its strings.
        assert_eq!(split_multi_sz(&utf16("A\0B")), ["A", "B"]);
    }

    #[test]
    fn nodes_of_one_device_merge_by_mac() {
        let nodes = [
            node(HFP, "WH-1000XM4 Hands-Free AG", Some(60)),
            node(A2DP, "WH-1000XM4 Avrcp Transport", Some(55)),
            node(DEV, "WH-1000XM4", None),
            node(LE, "MX Master 3", Some(18)),
            node(
                LE_SERVICE,
                "Bluetooth Low Energy GATT compliant HID device",
                None,
            ),
        ];
        assert_eq!(
            summary(&merge(&nodes, UNKNOWN)),
            [
                ("AA:BB:CC:DD:EE:01".into(), "WH-1000XM4".into(), Some(55)),
                ("D6:D4:C4:A1:B2:C3".into(), "MX Master 3".into(), Some(18)),
            ]
        );
    }

    #[test]
    fn devices_without_a_level_need_windows_to_say_they_are_connected() {
        let nodes = [
            node(DEV, "Speaker", None),
            node(A2DP, "Speaker Avrcp Transport", None),
        ];
        let listed =
            |endpoints: &[Endpoint]| summary(&merge(&nodes, Connections::Endpoints(endpoints)));
        let speaker = vec![(
            "AA:BB:CC:DD:EE:01".to_owned(),
            "Party speaker".to_owned(),
            None,
        )];
        assert_eq!(
            listed(&[endpoint("AA:BB:CC:DD:EE:01", "Party speaker", true)]),
            speaker
        );
        assert!(listed(&[endpoint("AA:BB:CC:DD:EE:01", "Party speaker", false)]).is_empty());
        // An endpoint that doesn't say, no endpoint, or no connection state at all.
        let silent = Endpoint {
            connected: None,
            ..endpoint("AA:BB:CC:DD:EE:01", "Party speaker", true)
        };
        assert!(listed(&[silent]).is_empty());
        assert!(listed(&[]).is_empty());
        assert!(merge(&nodes, UNKNOWN).is_empty());
    }

    #[test]
    fn non_bluetooth_and_unparseable_nodes_are_ignored() {
        let nodes = [
            node(r"USB\VID_046D&PID_C52B\AABBCCDDEE01", "Receiver", Some(50)),
            node(
                r"BTHENUM\{0000110B-0000-1000-8000-00805F9B34FB}\7&2A8E1A7B&0",
                "Odd",
                Some(50),
            ),
        ];
        assert!(merge(&nodes, UNKNOWN).is_empty());
    }

    #[test]
    fn levels_are_clamped_and_names_fall_back_to_the_mac() {
        let nodes = [Node {
            instance_id: LE.into(),
            name: Some("   ".into()),
            battery: Some(180),
            ..Node::default()
        }];
        assert_eq!(
            summary(&merge(&nodes, UNKNOWN)),
            [(
                "D6:D4:C4:A1:B2:C3".into(),
                "D6:D4:C4:A1:B2:C3".into(),
                Some(100)
            )]
        );
    }

    #[test]
    fn disconnected_devices_are_hidden() {
        let nodes = [
            node(HFP, "Headphones Hands-Free AG", Some(60)),
            node(LE, "Mouse", Some(18)),
        ];
        let endpoints = [
            endpoint("AA:BB:CC:DD:EE:01", "My headphones", false),
            endpoint("D6:D4:C4:A1:B2:C3", "MX Master 3", true),
        ];
        assert_eq!(
            summary(&merge(&nodes, Connections::Endpoints(&endpoints))),
            [("D6:D4:C4:A1:B2:C3".into(), "MX Master 3".into(), Some(18))]
        );
    }

    #[test]
    fn the_settings_name_wins_and_either_endpoint_counts_as_connected() {
        let nodes = [node(HFP, "WH-1000XM4 Hands-Free AG", Some(60))];
        let endpoints = [
            // A dual-mode device: classic (not connected) and LE (connected).
            endpoint("AA:BB:CC:DD:EE:01", "", false),
            endpoint("AA:BB:CC:DD:EE:01", "Desk headphones", true),
        ];
        assert_eq!(
            summary(&merge(&nodes, Connections::Endpoints(&endpoints))),
            [(
                "AA:BB:CC:DD:EE:01".into(),
                "Desk headphones".into(),
                Some(60)
            )]
        );
    }

    #[test]
    fn devices_with_a_level_and_without_an_endpoint_are_kept() {
        let nodes = [node(LE, "Mouse", Some(18))];
        let endpoints = [endpoint("11:22:33:44:55:66", "Other", false)];
        assert_eq!(merge(&nodes, Connections::Endpoints(&endpoints)).len(), 1);
        assert_eq!(merge(&nodes, Connections::Endpoints(&[])).len(), 1);
        let silent = Endpoint {
            connected: None,
            ..endpoint("D6:D4:C4:A1:B2:C3", "MX Master 3", false)
        };
        assert_eq!(
            summary(&merge(&nodes, Connections::Endpoints(&[silent]))),
            [("D6:D4:C4:A1:B2:C3".into(), "MX Master 3".into(), Some(18))]
        );
    }

    #[test]
    fn kinds_come_from_the_appearance_then_the_class_of_the_endpoint_then_the_node() {
        let kinds = |endpoint: Endpoint, node_cod: Option<u32>| {
            let nodes = [Node {
                cod: node_cod,
                ..node(DEV, "Device", None)
            }];
            let endpoints = [Endpoint {
                connected: Some(true),
                ..endpoint
            }];
            merge(&nodes, Connections::Endpoints(&endpoints))
                .remove(0)
                .kinds
        };
        let at = |cod: Option<u32>, appearance: Option<u16>| Endpoint {
            address: "AA:BB:CC:DD:EE:01".into(),
            cod,
            appearance,
            ..Endpoint::default()
        };
        use Kind::*;
        // Major 5, minor 0x20 (a mouse) and 0x10 (a keyboard); major 4, minor 1.
        let (mouse, keyboard, headset) = (0x0580, 0x0540, 0x0404);
        assert_eq!(kinds(at(Some(mouse), Some(0x03C1)), None), [Keyboard]);
        assert_eq!(kinds(at(Some(mouse), Some(0)), None), [Mouse]);
        assert_eq!(kinds(at(Some(mouse), None), Some(keyboard)), [Mouse]);
        // A class that says nothing falls through to the node's.
        assert_eq!(kinds(at(Some(0), None), Some(headset)), [Headset]);
        assert_eq!(kinds(at(None, None), Some(0x24_0404)), [Headset]);
        assert_eq!(kinds(at(None, None), None), []);
    }

    #[test]
    fn device_containers_answer_when_the_endpoints_cant() {
        const HEADSET: u128 = 0x1111_2222_3333_4444_5555_6666_7777_8888;
        const MOUSE: u128 = 0x9999_AAAA_BBBB_CCCC_DDDD_EEEE_FFFF_0000;
        let in_container = |id: &str, battery, container| Node {
            container,
            ..node(id, "Device", battery)
        };
        let nodes = [
            in_container(DEV, None, Some(HEADSET)),
            in_container(A2DP, None, Some(HEADSET)),
            in_container(LE, Some(40), Some(MOUSE)),
        ];
        let both = HashMap::from([(HEADSET, true), (MOUSE, true)]);
        assert_eq!(merge(&nodes, Connections::Containers(&both)).len(), 2);
        let away = HashMap::from([(HEADSET, false), (MOUSE, false)]);
        assert!(merge(&nodes, Connections::Containers(&away)).is_empty());
        // A container that doesn't say: the v1 rule for a level, hidden without one.
        let none = HashMap::new();
        assert_eq!(
            summary(&merge(&nodes, Connections::Containers(&none))),
            [("D6:D4:C4:A1:B2:C3".into(), "Device".into(), Some(40))]
        );
    }

    #[test]
    fn integers_of_any_type_decode() {
        use prop_type::*;
        assert_eq!(int_value(BYTE, &[5]), Some(5));
        assert_eq!(int_value(SBYTE, &[5]), Some(5));
        assert_eq!(int_value(SBYTE, &[0xFF]), None, "negative");
        assert_eq!(int_value(UINT16, &[0x20, 0x00]), Some(0x20));
        assert_eq!(int_value(INT16, &[0xC1, 0x03]), Some(0x03C1));
        assert_eq!(int_value(INT16, &[0x00, 0x80]), None, "negative");
        assert_eq!(
            int_value(UINT32, &[0x04, 0x04, 0x24, 0x00]),
            Some(0x24_0404)
        );
        assert_eq!(int_value(INT32, &[0x80, 0x05, 0, 0]), Some(0x0580));
        assert_eq!(int_value(INT32, &[0, 0, 0, 0x80]), None, "negative");
        assert_eq!(int_value(UINT32, &[1, 2]), None, "too short");
        assert_eq!(int_value(EMPTY, &[]), None);
        assert_eq!(int_value(18, &[0x41, 0]), None, "a string");
    }

    #[test]
    fn raw_values_describe_themselves_for_the_log() {
        use prop_type::*;
        assert_eq!(describe_int(None), "missing");
        assert_eq!(describe_int(Some((EMPTY, &[]))), "empty");
        assert_eq!(describe_int(Some((UINT16, &[0x20, 0]))), "0x20 (type 5)");
        assert_eq!(
            describe_int(Some((18, &[0x41, 0]))),
            "not a number (type 18, 2 bytes)"
        );
    }

    #[test]
    fn the_class_of_device_is_rebuilt_from_its_major_and_minor() {
        assert_eq!(class_of_device(Some(5), Some(0x20)), Some(0x0580));
        assert_eq!(class_of_device(Some(5), Some(0x10)), Some(0x0540));
        assert_eq!(class_of_device(Some(4), Some(0x01)), Some(0x0404));
        assert_eq!(class_of_device(Some(1), None), Some(0x0100));
        // Only the bits each field has.
        assert_eq!(class_of_device(Some(0x25), Some(0x41)), Some(0x0504));
        assert_eq!(class_of_device(None, Some(0x20)), None);
    }

    #[test]
    fn guids_parse_from_bytes_and_text() {
        // {8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}
        let bytes = [
            0x06, 0xD2, 0x7E, 0x8C, 0x8A, 0x3F, 0x27, 0x48, 0xB3, 0xAB, 0xAE, 0x9E, 0x1F, 0xAE,
            0xFC, 0x6C,
        ];
        let id = 0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c;
        assert_eq!(guid(&bytes), Some(id));
        assert_eq!(guid(&bytes[..15]), None);
        assert_eq!(
            guid_from_text("{8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}"),
            Some(id)
        );
        assert_eq!(
            guid_from_text("8c7ed206-3f8a-4827-b3ab-ae9e1faefc6c"),
            Some(id)
        );
        assert_eq!(
            guid_from_text("{00000000-0000-0000-ffff-ffffffffffff}"),
            Some(0xFFFF_FFFF_FFFF_FFFF)
        );
        assert_eq!(
            guid_from_text("{8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6}"),
            None
        );
        assert_eq!(guid_from_text("{8C7ED2063F8A4827B3ABAE9E1FAEFC6C}"), None);
        assert_eq!(
            guid_from_text("{8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6G}"),
            None
        );
        assert_eq!(
            guid_from_text("{+C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}"),
            None
        );
        assert_eq!(guid_from_text(""), None);
    }

    #[test]
    fn a_miss_is_logged_only_when_no_device_with_a_level_has_an_endpoint() {
        let nodes = [node(LE, "Mouse", Some(18)), node(DEV, "Speaker", None)];
        let other = endpoint("11:22:33:44:55:66", "Other", true);
        let mouse = endpoint("D6:D4:C4:A1:B2:C3", "Mouse", true);
        assert_eq!(
            endpoint_misses(&nodes, std::slice::from_ref(&other)).as_deref(),
            Some("none of the 1 paired endpoints belongs to the 1 devices with a level")
        );
        assert_eq!(endpoint_misses(&nodes, &[other.clone(), mouse]), None);
        assert_eq!(endpoint_misses(&nodes[1..], &[other]), None, "no level");
    }
}
