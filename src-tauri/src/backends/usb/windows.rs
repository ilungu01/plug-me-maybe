//! Windows: whether a USB device is built in, where a device is when nusb has no port
//! chain for it, and its HID usages (PLAN §4.1, §4.2).
//!
//! - **Built in.** Windows groups devices into containers, one per physical device.
//!   Whatever is part of the computer itself is in the local machine's container, which
//!   `DEVPKEY_Device_InLocalMachineContainer` says directly; failing that, the
//!   container ID does: the local machine's is `{00000000-0000-0000-FFFF-FFFFFFFFFFFF}`.
//! - **HID usages.** One device query lists every enabled HID collection with its
//!   usage page and usage, and the device node it belongs to. Each one goes to the
//!   listed USB device above that node. Never through the container: every built-in
//!   device shares the computer's.

use std::collections::HashSet;

use super::short_hash;

/// The local machine's container ID, in the layout of `GUID::from_u128`.
const LOCAL_MACHINE: u128 = 0x0000_0000_0000_0000_FFFF_FFFF_FFFF_FFFF;

/// Built in when the device is in the local machine's container; unknown when Windows
/// says neither. The container ID is read only when the first answer is missing.
fn verdict(
    in_local_machine: Option<bool>,
    container: impl FnOnce() -> Option<u128>,
) -> Option<bool> {
    in_local_machine.or_else(|| container().map(|id| id == LOCAL_MACHINE))
}

/// A `DEVPROP_TYPE_GUID` value: `Data1`, `Data2` and `Data3` little-endian, then the
/// eight bytes of `Data4`; as `GUID::from_u128` lays it out.
fn guid(bytes: &[u8]) -> Option<u128> {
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

/// Where the device is when nusb has no port chain: `x<hash of the hub's instance
/// ID>-<port number>`. The instance ID can hold the hub's serial number, so only its
/// hash goes into the device's id.
fn fallback_location(parent_instance_id: &str, port_number: u32) -> String {
    format!(
        "x{}-{port_number}",
        short_hash(parent_instance_id.as_bytes())
    )
}

/// The listed device a HID collection belongs to: the first of its device node's
/// ancestors, nearest first and at most three levels up, whose instance ID is a
/// listed device's (`listed` holds them in upper case; case is ignored). On a composite
/// device the collection sits under the device's interface node (`USB\…&MI_01`), not
/// under the device itself.
fn first_listed(
    ancestors: impl IntoIterator<Item = String>,
    listed: &HashSet<String>,
) -> Option<String> {
    ancestors
        .into_iter()
        .take(3)
        .map(|id| id.to_uppercase())
        .find(|id| listed.contains(id))
}

#[cfg(windows)]
pub use ffi::Extras;

#[cfg(windows)]
mod ffi {
    use std::collections::{HashMap, HashSet};

    use nusb::DeviceInfo;
    use windows_sys::Win32::Devices::DeviceQuery::DevObjectTypeDeviceInterface;
    use windows_sys::Win32::Devices::HumanInterfaceDevice::{
        DEVPKEY_DeviceInterface_HID_UsageId, DEVPKEY_DeviceInterface_HID_UsagePage,
        GUID_DEVINTERFACE_HID,
    };
    use windows_sys::Win32::Devices::Properties::{
        DEVPKEY_Device_InstanceId, DEVPKEY_DeviceInterface_ClassGuid,
        DEVPKEY_DeviceInterface_Enabled, DEVPROP_BOOLEAN, DEVPROP_TRUE, DEVPROP_TYPE_BOOLEAN,
        DEVPROP_TYPE_GUID,
    };
    use windows_sys::Win32::Foundation::DEVPROPKEY;

    use super::super::list::note_once;
    use super::super::{UsbInfo, add_usage};
    use super::{fallback_location, first_listed, guid, verdict};
    use crate::backends::kind::HidUsage;
    use crate::backends::win32::{
        Objects, devnode_id, devnode_property, equals, key, locate_devnode, parent_devnode,
        string_prop, u16_prop,
    };

    /// `DEVPKEY_Device_ContainerId` (GUID) and `DEVPKEY_Device_InLocalMachineContainer`
    /// (BOOLEAN).
    const CONTAINER_ID: DEVPROPKEY = key(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c, 2);
    const IN_LOCAL_MACHINE: DEVPROPKEY = key(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c, 4);

    /// What one listing needs besides nusb's devices: the HID usages.
    pub struct Extras {
        /// The HID usages of each listed device, by its instance ID in upper case.
        usages: HashMap<String, Vec<HidUsage>>,
    }

    impl Extras {
        pub fn new(listed: &[DeviceInfo]) -> Self {
            let ids: HashSet<String> = listed
                .iter()
                .map(|device| device.instance_id().to_string_lossy().to_uppercase())
                .collect();
            let usages = hid_usages(&ids).unwrap_or_else(|e| {
                note_once(&format!("couldn't read HID usages ({e})"));
                HashMap::new()
            });
            Self { usages }
        }

        /// Whether the device is built in, its location when it has no port chain, and
        /// its HID usages. A device unplugged since the listing has no device node, and
        /// shows.
        pub fn apply(&self, device: &DeviceInfo, info: &mut UsbInfo) {
            if info.port_chain.is_empty() {
                info.fallback_location = fallback_location(
                    &device.parent_instance_id().to_string_lossy(),
                    device.port_number(),
                );
            }
            let instance_id = device.instance_id().to_string_lossy();
            info.built_in = locate_devnode(&instance_id).and_then(|devinst| {
                // DEVPROP_FALSE is 0, DEVPROP_TRUE is 0xFF.
                let in_local_machine =
                    devnode_property(devinst, &IN_LOCAL_MACHINE, DEVPROP_TYPE_BOOLEAN)
                        .and_then(|value| value.first().map(|&b| b != 0));
                verdict(in_local_machine, || {
                    devnode_property(devinst, &CONTAINER_ID, DEVPROP_TYPE_GUID)
                        .as_deref()
                        .and_then(guid)
                })
            });
            if let Some(usages) = self.usages.get(&instance_id.to_uppercase()) {
                info.hid_usages.clone_from(usages);
            }
        }
    }

    /// The usages of every enabled HID collection, by the listed device it belongs to.
    /// Nothing is opened: the query reads what Windows keeps for each collection.
    fn hid_usages(listed: &HashSet<String>) -> Result<HashMap<String, Vec<HidUsage>>, String> {
        let enabled: DEVPROP_BOOLEAN = DEVPROP_TRUE;
        let filter = [
            equals(
                DEVPKEY_DeviceInterface_ClassGuid,
                DEVPROP_TYPE_GUID,
                &GUID_DEVINTERFACE_HID,
            ),
            equals(
                DEVPKEY_DeviceInterface_Enabled,
                DEVPROP_TYPE_BOOLEAN,
                &enabled,
            ),
        ];
        let objects = Objects::query(
            DevObjectTypeDeviceInterface,
            &[
                DEVPKEY_DeviceInterface_HID_UsagePage,
                DEVPKEY_DeviceInterface_HID_UsageId,
                DEVPKEY_Device_InstanceId,
            ],
            &filter,
        )?;
        let mut found: HashMap<String, Vec<HidUsage>> = HashMap::new();
        for object in objects.iter() {
            let page = u16_prop(object, &DEVPKEY_DeviceInterface_HID_UsagePage);
            let usage = u16_prop(object, &DEVPKEY_DeviceInterface_HID_UsageId);
            let node = string_prop(object, &DEVPKEY_Device_InstanceId);
            let (Some(page), Some(usage), Some(node)) = (page, usage, node) else {
                continue;
            };
            let Some(start) = locate_devnode(&node) else {
                continue;
            };
            let ancestors =
                std::iter::successors(parent_devnode(start), |&node| parent_devnode(node))
                    .map_while(devnode_id);
            if let Some(owner) = first_listed(ancestors, listed) {
                add_usage(found.entry(owner).or_default(), HidUsage::new(page, usage));
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_local_machine_container_means_built_in() {
        assert_eq!(verdict(Some(true), || None), Some(true));
        assert_eq!(verdict(Some(false), || Some(LOCAL_MACHINE)), Some(false));
        assert_eq!(verdict(None, || Some(LOCAL_MACHINE)), Some(true));
        assert_eq!(verdict(None, || Some(0x1234)), Some(false));
        assert_eq!(verdict(None, || None), None);
        // The container ID isn't read when the first answer is there.
        assert_eq!(verdict(Some(true), || unreachable!()), Some(true));
    }

    #[test]
    fn guids_parse_in_windows_layout() {
        // {00000000-0000-0000-FFFF-FFFFFFFFFFFF}
        let mut local = [0u8; 16];
        local[8..].fill(0xFF);
        assert_eq!(guid(&local), Some(LOCAL_MACHINE));
        // {8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}
        let bytes = [
            0x06, 0xD2, 0x7E, 0x8C, 0x8A, 0x3F, 0x27, 0x48, 0xB3, 0xAB, 0xAE, 0x9E, 0x1F, 0xAE,
            0xFC, 0x6C,
        ];
        assert_eq!(guid(&bytes), Some(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c));
        assert_eq!(guid(&bytes[..15]), None);
    }

    #[test]
    fn a_hid_collection_belongs_to_the_nearest_listed_ancestor() {
        let listed: HashSet<String> = [
            r"USB\VID_046D&PID_C52B\5&1A2B3C4D&0&2",
            r"USB\VID_05E3&PID_0610\5&2B3A1E4C&0&1",
            r"USB\VID_046D&PID_C08B\0123456789AB",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let chain = |ids: &[&str]| ids.iter().map(|&id| id.to_owned()).collect::<Vec<_>>();
        // A composite receiver: collection → interface node → the device.
        let composite = chain(&[
            r"USB\VID_046D&PID_C52B&MI_02\6&3C4D5E6F&0&0002",
            r"usb\vid_046d&pid_c52b\5&1a2b3c4d&0&2",
            r"USB\VID_05E3&PID_0610\5&2B3A1E4C&0&1",
        ]);
        assert_eq!(
            first_listed(composite, &listed).as_deref(),
            Some(r"USB\VID_046D&PID_C52B\5&1A2B3C4D&0&2")
        );
        // A single-interface device, right under it; its hub is further up.
        let direct = chain(&[
            r"USB\VID_046D&PID_C08B\0123456789AB",
            r"USB\VID_05E3&PID_0610\5&2B3A1E4C&0&1",
        ]);
        assert_eq!(
            first_listed(direct, &listed).as_deref(),
            Some(r"USB\VID_046D&PID_C08B\0123456789AB")
        );
        // Never more than three levels up.
        let deep = chain(&[
            r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002046D_PID&B023\7&1",
            r"BTH\MS_BTHPAN\6&2",
            r"USB\VID_8087&PID_0029\5&3",
            r"USB\VID_05E3&PID_0610\5&2B3A1E4C&0&1",
        ]);
        assert_eq!(first_listed(deep, &listed), None);
        assert_eq!(first_listed(Vec::new(), &listed), None);
    }

    #[test]
    fn the_fallback_location_hides_the_hubs_id() {
        let id = r"USB\VID_05E3&PID_0610\5&2B3A1E4C&0&1";
        let location = fallback_location(id, 3);
        assert_eq!(location, format!("x{}-3", short_hash(id.as_bytes())));
        assert!(!location.contains("VID"));
        assert_eq!(location.len(), "x".len() + 8 + "-3".len());
    }
}
