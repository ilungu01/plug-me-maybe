//! Windows: whether a USB device is built in, and where a device is when nusb has no
//! port chain for it (PLAN §4.1).
//!
//! Windows groups devices into containers, one per physical device. Whatever is part of
//! the computer itself is in the local machine's container, which
//! `DEVPKEY_Device_InLocalMachineContainer` says directly; failing that, the container
//! ID does: the local machine's is `{00000000-0000-0000-FFFF-FFFFFFFFFFFF}`.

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

#[cfg(windows)]
pub use ffi::Extras;

#[cfg(windows)]
mod ffi {
    use nusb::DeviceInfo;
    use windows_sys::Win32::Devices::Properties::{DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_GUID};
    use windows_sys::Win32::Foundation::DEVPROPKEY;

    use super::super::UsbInfo;
    use super::{fallback_location, guid, verdict};
    use crate::backends::win32::{devnode_property, key, locate_devnode};

    /// `DEVPKEY_Device_ContainerId` (GUID) and `DEVPKEY_Device_InLocalMachineContainer`
    /// (BOOLEAN).
    const CONTAINER_ID: DEVPROPKEY = key(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c, 2);
    const IN_LOCAL_MACHINE: DEVPROPKEY = key(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c, 4);

    /// Nothing to prepare: each device is looked up on its own.
    pub struct Extras;

    impl Extras {
        pub fn new() -> Self {
            Self
        }

        /// Whether the device is built in, and its location when it has no port chain.
        /// A device unplugged since the listing has no device node, and shows.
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
        }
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
    fn the_fallback_location_hides_the_hubs_id() {
        let id = r"USB\VID_05E3&PID_0610\5&2B3A1E4C&0&1";
        let location = fallback_location(id, 3);
        assert_eq!(location, format!("x{}-3", short_hash(id.as_bytes())));
        assert!(!location.contains("VID"));
        assert_eq!(location.len(), "x".len() + 8 + "-3".len());
    }
}
