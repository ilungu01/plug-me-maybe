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
//! Both come from one documented API, `DevGetObjects` (Windows 10 1809+): two calls
//! per read, no change events (a read takes milliseconds, so the interval poll is
//! enough). Only paired endpoints are queried, which never starts a Bluetooth scan.
//!
//! The parsing below is pure and compiled on every OS so it is tested everywhere;
//! only the FFI at the bottom is Windows-only.

use std::collections::BTreeMap;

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

/// `aa:bb:cc:dd:ee:ff`, `AA-BB-…` or `aabbccddeeff` → `AA:BB:CC:DD:EE:FF`.
pub fn normalize_mac(raw: &str) -> Option<String> {
    let digits: String = raw
        .trim()
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | '.'))
        .collect();
    if digits.len() != 12
        || !digits.bytes().all(|b| b.is_ascii_hexdigit())
        || digits.bytes().all(|b| b == b'0')
    {
        return None;
    }
    let upper = digits.to_ascii_uppercase();
    let pairs: Vec<&str> = (0..12).step_by(2).map(|i| &upper[i..i + 2]).collect();
    Some(pairs.join(":"))
}

/// An endpoint's address: its `DeviceAddress` property, or else the end of its
/// object ID (`Bluetooth#Bluetooth<adapter>-<device>`).
pub fn endpoint_address(device_address: Option<&str>, object_id: &str) -> Option<String> {
    device_address
        .and_then(normalize_mac)
        .or_else(|| object_id.rsplit('-').next().and_then(normalize_mac))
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
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Devices::DeviceQuery::{
        DEV_OBJECT, DEV_OBJECT_TYPE, DEVPROP_FILTER_EXPRESSION, DEVPROP_OPERATOR,
        DEVPROP_OPERATOR_EQUALS, DEVPROP_OPERATOR_EQUALS_IGNORE_CASE, DEVPROP_OPERATOR_OR_CLOSE,
        DEVPROP_OPERATOR_OR_OPEN, DevFreeObjects, DevGetObjects, DevObjectTypeAEP,
        DevObjectTypeDevice, DevQueryFlagNone,
    };
    use windows_sys::Win32::Devices::Properties::{
        DEVPKEY_Device_EnumeratorName, DEVPKEY_Device_IsPresent, DEVPKEY_NAME, DEVPROP_BOOLEAN,
        DEVPROP_STORE_SYSTEM, DEVPROP_TRUE, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE,
        DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING, DEVPROPCOMPKEY, DEVPROPERTY, DEVPROPTYPE,
    };
    use windows_sys::Win32::Foundation::DEVPROPKEY;
    use windows_sys::core::GUID;

    use super::{ENUMERATORS, Endpoint, Node, endpoint_address, merge};
    use crate::backends::Backend;
    use crate::model::Device;

    /// The level shown in Settings → Bluetooth (BYTE, percent).
    const DEVPKEY_BLUETOOTH_BATTERY: DEVPROPKEY = key(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5, 2);
    const AEP_IS_CONNECTED: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 7);
    const AEP_DEVICE_ADDRESS: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 12);
    const AEP_IS_PAIRED: DEVPROPKEY = key(0xa35996ab_11cf_4935_8b61_a6761081ecdf, 16);
    const AEP_PROTOCOL_ID: DEVPROPKEY = key(0x3b2ce006_5e61_4fde_bab8_9b8aac9b26df, 5);
    const PROTOCOL_BLUETOOTH: GUID = GUID::from_u128(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974);
    const PROTOCOL_BLUETOOTH_LE: GUID = GUID::from_u128(0xbb7bb05e_5972_42b5_94fc_76eaa7084d49);

    const fn key(fmtid: u128, pid: u32) -> DEVPROPKEY {
        DEVPROPKEY {
            fmtid: GUID::from_u128(fmtid),
            pid,
        }
    }

    pub struct WindowsBackend {
        /// Log the missing connection state once, not on every read.
        warned: AtomicBool,
    }

    impl WindowsBackend {
        pub fn new() -> Self {
            Self {
                warned: AtomicBool::new(false),
            }
        }
    }

    impl Default for WindowsBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Backend for WindowsBackend {
        fn read(&self) -> anyhow::Result<Vec<Device>> {
            let nodes = read_nodes().map_err(|e| {
                anyhow::anyhow!("Couldn't read Bluetooth devices from Windows ({e})")
            })?;
            let endpoints = match read_endpoints() {
                Ok(endpoints) => Some(endpoints),
                Err(e) => {
                    if !self.warned.swap(true, Ordering::Relaxed) {
                        eprintln!(
                            "windows: can't tell which devices are connected ({e}); showing all"
                        );
                    }
                    None
                }
            };
            Ok(merge(&nodes, endpoints.as_deref()))
        }
    }

    /// Present Bluetooth device nodes with their name and battery level.
    fn read_nodes() -> Result<Vec<Node>, String> {
        let present: DEVPROP_BOOLEAN = DEVPROP_TRUE;
        let enumerators: Vec<Vec<u16>> = ENUMERATORS.iter().map(|e| wide(e)).collect();
        let mut filter = vec![
            equals(DEVPKEY_Device_IsPresent, DEVPROP_TYPE_BOOLEAN, &present),
            logical(DEVPROP_OPERATOR_OR_OPEN),
        ];
        for name in &enumerators {
            filter.push(string_equals_ignore_case(
                DEVPKEY_Device_EnumeratorName,
                name,
            ));
        }
        filter.push(logical(DEVPROP_OPERATOR_OR_CLOSE));

        let objects = Objects::query(
            DevObjectTypeDevice,
            &[DEVPKEY_NAME, DEVPKEY_BLUETOOTH_BATTERY],
            &filter,
        )?;
        Ok(objects
            .iter()
            .map(|object| Node {
                // A device object's ID is its instance ID.
                instance_id: object_id(object),
                name: string_prop(object, &DEVPKEY_NAME),
                battery: byte_prop(object, &DEVPKEY_BLUETOOTH_BATTERY),
            })
            .collect())
    }

    /// Paired Bluetooth (classic and LE) association endpoints. Paired only: asking
    /// for unpaired ones is what makes Windows scan.
    fn read_endpoints() -> Result<Vec<Endpoint>, String> {
        let paired: DEVPROP_BOOLEAN = DEVPROP_TRUE;
        let filter = [
            equals(AEP_IS_PAIRED, DEVPROP_TYPE_BOOLEAN, &paired),
            logical(DEVPROP_OPERATOR_OR_OPEN),
            equals(AEP_PROTOCOL_ID, DEVPROP_TYPE_GUID, &PROTOCOL_BLUETOOTH),
            equals(AEP_PROTOCOL_ID, DEVPROP_TYPE_GUID, &PROTOCOL_BLUETOOTH_LE),
            logical(DEVPROP_OPERATOR_OR_CLOSE),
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

    /// The result of one `DevGetObjects` call, freed on drop.
    struct Objects {
        count: u32,
        list: *const DEV_OBJECT,
    }

    impl Objects {
        fn query(
            kind: DEV_OBJECT_TYPE,
            properties: &[DEVPROPKEY],
            filter: &[DEVPROP_FILTER_EXPRESSION],
        ) -> Result<Self, String> {
            let requested: Vec<DEVPROPCOMPKEY> = properties.iter().map(|&k| compkey(k)).collect();
            let mut count = 0u32;
            let mut list: *mut DEV_OBJECT = std::ptr::null_mut();
            // SAFETY: every pointer is valid for the call (the filter's value buffers
            // point at locals of the caller), and the out-params are written only by
            // the call. The list is freed exactly once, in `drop`.
            let hr = unsafe {
                DevGetObjects(
                    kind,
                    DevQueryFlagNone as u32,
                    requested.len() as u32,
                    requested.as_ptr(),
                    filter.len() as u32,
                    filter.as_ptr(),
                    &mut count,
                    &mut list,
                )
            };
            if hr < 0 {
                return Err(format!("DevGetObjects failed: 0x{:08X}", hr as u32));
            }
            Ok(Self { count, list })
        }

        fn iter(&self) -> impl Iterator<Item = &DEV_OBJECT> {
            let objects: &[DEV_OBJECT] = if self.list.is_null() {
                &[]
            } else {
                // SAFETY: DevGetObjects returned `count` objects at `list`, alive until drop.
                unsafe { std::slice::from_raw_parts(self.list, self.count as usize) }
            };
            objects.iter()
        }
    }

    impl Drop for Objects {
        fn drop(&mut self) {
            if !self.list.is_null() {
                // SAFETY: allocated by DevGetObjects and not freed before.
                unsafe { DevFreeObjects(self.count, self.list) };
            }
        }
    }

    fn compkey(key: DEVPROPKEY) -> DEVPROPCOMPKEY {
        DEVPROPCOMPKEY {
            Key: key,
            Store: DEVPROP_STORE_SYSTEM,
            LocaleName: std::ptr::null(),
        }
    }

    fn same_key(a: &DEVPROPKEY, b: &DEVPROPKEY) -> bool {
        let (x, y) = (&a.fmtid, &b.fmtid);
        a.pid == b.pid
            && x.data1 == y.data1
            && x.data2 == y.data2
            && x.data3 == y.data3
            && x.data4 == y.data4
    }

    /// A filter clause: `key == *value`. `value` must outlive the query.
    fn equals<T>(key: DEVPROPKEY, kind: DEVPROPTYPE, value: &T) -> DEVPROP_FILTER_EXPRESSION {
        clause(
            DEVPROP_OPERATOR_EQUALS,
            key,
            kind,
            value as *const T as *mut c_void,
            size_of::<T>(),
        )
    }

    /// A filter clause: a string property equals `value` (NUL-terminated UTF-16).
    fn string_equals_ignore_case(key: DEVPROPKEY, value: &[u16]) -> DEVPROP_FILTER_EXPRESSION {
        clause(
            DEVPROP_OPERATOR_EQUALS_IGNORE_CASE,
            key,
            DEVPROP_TYPE_STRING,
            value.as_ptr() as *mut c_void,
            size_of_val(value),
        )
    }

    fn clause(
        operator: DEVPROP_OPERATOR,
        key: DEVPROPKEY,
        kind: DEVPROPTYPE,
        buffer: *mut c_void,
        size: usize,
    ) -> DEVPROP_FILTER_EXPRESSION {
        DEVPROP_FILTER_EXPRESSION {
            Operator: operator,
            Property: DEVPROPERTY {
                CompKey: compkey(key),
                Type: kind,
                BufferSize: size as u32,
                Buffer: buffer,
            },
        }
    }

    /// `OR_OPEN` / `OR_CLOSE`: grouping, no property.
    fn logical(operator: DEVPROP_OPERATOR) -> DEVPROP_FILTER_EXPRESSION {
        DEVPROP_FILTER_EXPRESSION {
            Operator: operator,
            Property: DEVPROPERTY::default(),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn object_id(object: &DEV_OBJECT) -> String {
        if object.pszObjectId.is_null() {
            return String::new();
        }
        // SAFETY: a NUL-terminated string owned by the object list.
        let len = unsafe {
            (0..)
                .take_while(|&i| *object.pszObjectId.add(i) != 0)
                .count()
        };
        // SAFETY: `len` u16s were just read from this pointer.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(object.pszObjectId, len) })
    }

    /// The property's bytes if it is present with the expected type.
    fn prop_bytes<'a>(
        object: &'a DEV_OBJECT,
        key: &DEVPROPKEY,
        kind: DEVPROPTYPE,
    ) -> Option<&'a [u8]> {
        if object.pProperties.is_null() {
            return None;
        }
        // SAFETY: `cPropertyCount` properties at `pProperties`, owned by the list.
        let properties = unsafe {
            std::slice::from_raw_parts(object.pProperties, object.cPropertyCount as usize)
        };
        let property = properties
            .iter()
            .find(|p| same_key(&p.CompKey.Key, key) && p.Type == kind)?;
        if property.Buffer.is_null() || property.BufferSize == 0 {
            return None;
        }
        // SAFETY: `BufferSize` bytes at `Buffer`, owned by the list.
        Some(unsafe {
            std::slice::from_raw_parts(property.Buffer as *const u8, property.BufferSize as usize)
        })
    }

    fn byte_prop(object: &DEV_OBJECT, key: &DEVPROPKEY) -> Option<u8> {
        prop_bytes(object, key, DEVPROP_TYPE_BYTE).map(|b| b[0])
    }

    fn bool_prop(object: &DEV_OBJECT, key: &DEVPROPKEY) -> Option<bool> {
        // DEVPROP_FALSE is 0, DEVPROP_TRUE is 0xFF.
        prop_bytes(object, key, DEVPROP_TYPE_BOOLEAN).map(|b| b[0] != 0)
    }

    fn string_prop(object: &DEV_OBJECT, key: &DEVPROPKEY) -> Option<String> {
        let bytes = prop_bytes(object, key, DEVPROP_TYPE_STRING)?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .take_while(|&unit| unit != 0)
            .collect();
        let text = String::from_utf16_lossy(&units);
        (!text.trim().is_empty()).then_some(text)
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
    fn addresses_are_normalized() {
        assert_eq!(
            normalize_mac("aa:bb:cc:dd:ee:0f").as_deref(),
            Some("AA:BB:CC:DD:EE:0F")
        );
        assert_eq!(
            normalize_mac("AA-BB-CC-DD-EE-0F").as_deref(),
            Some("AA:BB:CC:DD:EE:0F")
        );
        assert_eq!(
            normalize_mac(" aabbccddee0f ").as_deref(),
            Some("AA:BB:CC:DD:EE:0F")
        );
        assert_eq!(normalize_mac("aa:bb:cc:dd:ee"), None);
        assert_eq!(normalize_mac("gg:bb:cc:dd:ee:ff"), None);
        assert_eq!(normalize_mac("00:00:00:00:00:00"), None);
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
