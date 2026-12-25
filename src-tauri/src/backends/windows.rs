//! Windows: the battery level Windows itself shows in Settings → Bluetooth.
//!
//! - **Levels:** the device property `DEVPKEY_Bluetooth_Battery` (BYTE) on present
//!   Bluetooth device nodes (enumerators `BTHENUM`, `BTHLE`, `BTHLEDEVICE`). One
//!   physical device has several nodes (hands-free, audio, LE services…); they are
//!   merged by the MAC address in their instance IDs, keeping the lowest level.
//! - **Connected or not:** the battery property keeps its last value after a device
//!   disconnects, so devices are checked against the paired Bluetooth *association
//!   endpoints* (`System.Devices.Aep.IsConnected`), the objects Settings lists. They
//!   also carry the device's display name, including a rename in Settings.
//!
//! How they're read:
//! - **Levels:** the Configuration Manager (CfgMgr32), the long-standing device API:
//!   device IDs per enumerator, located (which skips devices that aren't present), then
//!   their name and level.
//! - **Connection state:** `DevGetObjects` (Windows 10 1809+) on the endpoints, one query
//!   per protocol. Only paired endpoints are queried, which never starts a Bluetooth scan.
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

use std::collections::BTreeMap;

use super::normalize_mac;
use crate::model::Device;

pub const SOURCE: &str = "windows";

/// Device-node enumerators that belong to Bluetooth devices.
const ENUMERATORS: &[&str] = &["BTHENUM", "BTHLE", "BTHLEDEVICE"];

/// A Bluetooth device node: one per profile or service of a device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Node {
    pub instance_id: String,
    pub name: Option<String>,
    pub battery: Option<u8>,
}

/// A paired Bluetooth association endpoint: a device as Settings → Bluetooth lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Endpoint {
    /// Normalized `AA:BB:CC:DD:EE:FF`.
    pub address: String,
    pub name: Option<String>,
    pub connected: bool,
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

/// Merges device nodes into devices and drops the disconnected ones.
///
/// `endpoints` is `None` when the connection state couldn't be read; then every
/// device with a level is shown. A device without a matching endpoint is shown too:
/// a device is hidden only when Windows says it isn't connected.
///
/// Name: the endpoint's (what Settings shows), else the shortest node name (the
/// device node "WH-1000XM4" rather than "WH-1000XM4 Hands-Free AG"), else the MAC.
pub fn merge(nodes: &[Node], endpoints: Option<&[Endpoint]>) -> Vec<Device> {
    #[derive(Default)]
    struct Merged<'a> {
        name: Option<&'a str>,
        battery: Option<u8>,
    }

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
    }

    // MAC → (connected, display name). A dual-mode device has a classic and an LE
    // endpoint with the same address: connected if either is.
    let mut status: BTreeMap<&str, (bool, Option<&str>)> = BTreeMap::new();
    for endpoint in endpoints.unwrap_or_default() {
        let entry = status.entry(endpoint.address.as_str()).or_default();
        entry.0 |= endpoint.connected;
        entry.1 = entry.1.or(non_empty(endpoint.name.as_deref()));
    }

    by_mac
        .into_iter()
        .filter_map(|(mac, merged)| {
            let battery = merged.battery?;
            let (connected, endpoint_name) =
                status.get(mac.as_str()).copied().unwrap_or((true, None));
            if !connected {
                return None;
            }
            let name = endpoint_name.or(merged.name).unwrap_or(&mac).to_owned();
            Some(Device::new(mac, name, Some(battery), SOURCE))
        })
        .collect()
}

#[cfg(windows)]
pub use ffi::WindowsBackend;

#[cfg(windows)]
mod ffi {
    use std::sync::{Mutex, PoisonError};

    use windows_sys::Win32::Devices::DeviceQuery::DevObjectTypeAEP;
    use windows_sys::Win32::Devices::Properties::{
        DEVPKEY_Device_FriendlyName, DEVPKEY_NAME, DEVPROP_BOOLEAN, DEVPROP_TRUE,
        DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING,
    };
    use windows_sys::Win32::Foundation::DEVPROPKEY;
    use windows_sys::core::GUID;

    use super::{ENUMERATORS, Endpoint, Node, endpoint_address, merge};
    use crate::backends::win32::{
        Objects, bool_prop, device_ids, devnode_property, diag_line, equals, key, locate_devnode,
        object_id, string_prop, text,
    };
    use crate::backends::{Backend, ReadRequest, SourceRead};

    /// The level shown in Settings → Bluetooth (BYTE, percent).
    const DEVPKEY_BLUETOOTH_BATTERY: DEVPROPKEY = key(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5, 2);
    const AEP_IS_CONNECTED: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 7);
    const AEP_DEVICE_ADDRESS: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 12);
    const AEP_IS_PAIRED: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 16);
    const AEP_PROTOCOL_ID: DEVPROPKEY = key(0x3b2ce006_5e61_4fde_bab8_9b8aac9b26df, 5);
    const PROTOCOL_BLUETOOTH: GUID = GUID::from_u128(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974);
    const PROTOCOL_BLUETOOTH_LE: GUID = GUID::from_u128(0xbb7bb05e_5972_42b5_94fc_76eaa7084d49);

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
            let nodes = match read_nodes() {
                Ok(nodes) => nodes,
                Err(e) => {
                    let message = format!("Couldn't read Bluetooth devices from Windows ({e})");
                    self.report_bluetooth(Some(message.clone()));
                    return SourceRead::failed(message);
                }
            };
            let endpoints = match read_endpoints() {
                Ok(endpoints) => {
                    self.report_bluetooth(None);
                    Some(endpoints)
                }
                Err(e) => {
                    self.report_bluetooth(Some(format!(
                        "can't tell which devices are connected ({e}); showing all"
                    )));
                    None
                }
            };
            SourceRead::ok(merge(&nodes, endpoints.as_deref()))
        }
    }

    /// Present Bluetooth device nodes with their name and battery level, from the
    /// Configuration Manager. An enumerator that can't be listed is skipped (one that
    /// has never had a device may not exist at all); only all of them failing is an
    /// error.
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
            instance_id,
        })
    }

    /// Paired Bluetooth (classic and LE) association endpoints. Paired only: asking
    /// for unpaired ones is what makes Windows scan.
    fn read_endpoints() -> Result<Vec<Endpoint>, String> {
        let mut endpoints = endpoints_of(&PROTOCOL_BLUETOOTH)?;
        endpoints.extend(endpoints_of(&PROTOCOL_BLUETOOTH_LE)?);
        Ok(endpoints)
    }

    /// The paired endpoints of one protocol. A query per protocol, rather than one
    /// query with an OR group, keeps the filter to plain ANDed comparisons.
    fn endpoints_of(protocol: &GUID) -> Result<Vec<Endpoint>, String> {
        let paired: DEVPROP_BOOLEAN = DEVPROP_TRUE;
        let filter = [
            equals(AEP_IS_PAIRED, DEVPROP_TYPE_BOOLEAN, &paired),
            equals(AEP_PROTOCOL_ID, DEVPROP_TYPE_GUID, protocol),
        ];
        let objects = Objects::query(
            DevObjectTypeAEP,
            &[AEP_DEVICE_ADDRESS, AEP_IS_CONNECTED, DEVPKEY_NAME],
            &filter,
        )?;
        Ok(objects
            .iter()
            .filter_map(|object| {
                let address = string_prop(object, &AEP_DEVICE_ADDRESS);
                // An endpoint without a connection state is skipped, so its device
                // counts as "unknown" and stays visible.
                Some(Endpoint {
                    address: endpoint_address(address.as_deref(), &object_id(object))?,
                    name: string_prop(object, &DEVPKEY_NAME),
                    connected: bool_prop(object, &AEP_IS_CONNECTED)?,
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
        }
    }

    fn endpoint(address: &str, name: &str, connected: bool) -> Endpoint {
        Endpoint {
            address: address.into(),
            name: Some(name.into()),
            connected,
        }
    }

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
            summary(&merge(&nodes, None)),
            [
                ("AA:BB:CC:DD:EE:01".into(), "WH-1000XM4".into(), Some(55)),
                ("D6:D4:C4:A1:B2:C3".into(), "MX Master 3".into(), Some(18)),
            ]
        );
    }

    #[test]
    fn devices_without_a_level_are_dropped() {
        let nodes = [
            node(DEV, "Speaker", None),
            node(A2DP, "Speaker Avrcp Transport", None),
        ];
        assert!(merge(&nodes, None).is_empty());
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
        assert!(merge(&nodes, None).is_empty());
    }

    #[test]
    fn levels_are_clamped_and_names_fall_back_to_the_mac() {
        let nodes = [Node {
            instance_id: LE.into(),
            name: Some("   ".into()),
            battery: Some(180),
        }];
        assert_eq!(
            summary(&merge(&nodes, None)),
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
            summary(&merge(&nodes, Some(&endpoints))),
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
            summary(&merge(&nodes, Some(&endpoints))),
            [(
                "AA:BB:CC:DD:EE:01".into(),
                "Desk headphones".into(),
                Some(60)
            )]
        );
    }

    #[test]
    fn devices_without_an_endpoint_are_kept() {
        let nodes = [node(LE, "Mouse", Some(18))];
        let endpoints = [endpoint("11:22:33:44:55:66", "Other", false)];
        assert_eq!(merge(&nodes, Some(&endpoints)).len(), 1);
        assert_eq!(merge(&nodes, Some(&[])).len(), 1);
    }
}
