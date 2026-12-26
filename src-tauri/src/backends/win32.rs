//! Windows helpers the sources share: the Configuration Manager (CfgMgr32), device
//! queries (`DevGetObjects`) and their property values, and the diagnostics log.
//!
//! **The diagnostics log** ([`diag_line`]) is one per process. It goes to stderr, which
//! `cargo run` shows, and to a file in `%TEMP%`, since a release build has no console.
//! The hedgehog-case source logs its reads there and the Bluetooth source its problems
//! (`bluetooth: …`), so one file has the whole picture. Each app start begins the file
//! afresh, and it stops growing at [`LOG_CAP`]. Its lock is held to write one line,
//! never across device I/O.

use std::ffi::c_void;
use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_ENUMERATOR, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CM_Get_Device_IDW, CM_Get_Parent, CM_LOCATE_DEVNODE_NORMAL,
    CM_Locate_DevNodeW, CR_BUFFER_SMALL, CR_SUCCESS, MAX_DEVICE_ID_LEN,
};
use windows_sys::Win32::Devices::DeviceQuery::{
    DEV_OBJECT, DEV_OBJECT_TYPE, DEVPROP_FILTER_EXPRESSION, DEVPROP_OPERATOR,
    DEVPROP_OPERATOR_EQUALS, DevFreeObjects, DevGetObjects, DevQueryFlagNone,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPROP_STORE_SYSTEM, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT16,
    DEVPROPCOMPKEY, DEVPROPERTY, DEVPROPTYPE,
};
use windows_sys::Win32::Foundation::{DEVPROPKEY, GetLastError};
use windows_sys::core::GUID;

// Pure, so it stays with the parsing in windows.rs, where its tests run on every OS.
use super::windows::split_multi_sz;

/// The diagnostics file, in `%TEMP%`. It kept the name of the flow that first wrote it.
const LOG_FILE: &str = "plug-me-maybe-hedgehog-case.log";
/// The diagnostics file stops growing here. A read adds one line of about 50 bytes,
/// so with the default interval (2 min) this lasts about four weeks. A read with a
/// new problem also adds its reports, up to about 9 KB, which can bring that down to
/// one or two weeks.
const LOG_CAP: u64 = 1024 * 1024;

/// The process's only log. A second [`Log`] would empty the file: it opens it with
/// `File::create`.
static DIAG: Mutex<Log> = Mutex::new(Log::new());

/// Adds a line to the diagnostics log (stderr and the file), opening the file at the
/// first line.
pub fn diag_line(text: &str) {
    DIAG.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .line(text);
}

/// Diagnostics: stderr and a file in `%TEMP%` (see the module docs).
struct Log {
    file: Option<File>,
    opened: bool,
    written: u64,
}

impl Log {
    const fn new() -> Self {
        Self {
            file: None,
            opened: false,
            written: 0,
        }
    }

    fn line(&mut self, text: &str) {
        eprintln!("hedgehog-case: {text}");
        if !self.opened {
            self.opened = true;
            let path = std::env::temp_dir().join(LOG_FILE);
            match File::create(&path) {
                Ok(file) => {
                    self.file = Some(file);
                    self.append(&format!(
                        "Plug Me Maybe {}: hedgehog-case log (times in UTC)",
                        env!("CARGO_PKG_VERSION")
                    ));
                }
                Err(e) => eprintln!("hedgehog-case: can't write {} ({e})", path.display()),
            }
        }
        self.append(text);
    }

    fn append(&mut self, text: &str) {
        if self.written >= LOG_CAP {
            return;
        }
        if let Some(file) = &mut self.file {
            let line = format!("{} {text}\n", utc_time_of_day());
            if file.write_all(line.as_bytes()).is_ok() {
                self.written += line.len() as u64;
            }
        }
    }
}

/// `HH:MM:SS.mmm`, in UTC.
fn utc_time_of_day() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        secs / 3600,
        secs / 60 % 60,
        secs % 60,
        now.subsec_millis()
    )
}

/// A property key from its format ID and property ID.
pub const fn key(fmtid: u128, pid: u32) -> DEVPROPKEY {
    DEVPROPKEY {
        fmtid: GUID::from_u128(fmtid),
        pid,
    }
}

/// The instance IDs under one enumerator, present or not.
pub fn device_ids(enumerator: &str) -> Result<Vec<String>, String> {
    let filter = wide(enumerator);
    // A device can appear between the two calls; then the list doesn't fit.
    for _ in 0..3 {
        let mut len = 0u32;
        // SAFETY: `filter` is NUL-terminated and `len` is written by the call.
        let cr = unsafe {
            CM_Get_Device_ID_List_SizeW(&mut len, filter.as_ptr(), CM_GETIDLIST_FILTER_ENUMERATOR)
        };
        if cr != CR_SUCCESS {
            return Err(format!("CM_Get_Device_ID_List_Size failed (CR {cr})"));
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        let mut buffer = vec![0u16; len as usize];
        // SAFETY: `buffer` holds `len` UTF-16 units, the size the call was given.
        let cr = unsafe {
            CM_Get_Device_ID_ListW(
                filter.as_ptr(),
                buffer.as_mut_ptr(),
                len,
                CM_GETIDLIST_FILTER_ENUMERATOR,
            )
        };
        match cr {
            CR_SUCCESS => return Ok(split_multi_sz(&buffer)),
            CR_BUFFER_SMALL => continue,
            _ => return Err(format!("CM_Get_Device_ID_List failed (CR {cr})")),
        }
    }
    Err("the device list kept changing".to_owned())
}

/// The device node of an instance ID, if the device is present: locating without
/// `CM_LOCATE_DEVNODE_PHANTOM` fails for devices that aren't.
pub fn locate_devnode(instance_id: &str) -> Option<u32> {
    let id = wide(instance_id);
    let mut devinst = 0u32;
    // SAFETY: `id` is NUL-terminated and `devinst` is written by the call.
    let cr = unsafe { CM_Locate_DevNodeW(&mut devinst, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
    (cr == CR_SUCCESS).then_some(devinst)
}

/// The parent of a device node, if it has one.
pub fn parent_devnode(devinst: u32) -> Option<u32> {
    let mut parent = 0u32;
    // SAFETY: `parent` is written by the call.
    let cr = unsafe { CM_Get_Parent(&mut parent, devinst, 0) };
    (cr == CR_SUCCESS).then_some(parent)
}

/// A device node's instance ID.
pub fn devnode_id(devinst: u32) -> Option<String> {
    let mut buffer = [0u16; MAX_DEVICE_ID_LEN as usize + 1];
    // SAFETY: `buffer` holds as many UTF-16 units as the call is told.
    let cr = unsafe { CM_Get_Device_IDW(devinst, buffer.as_mut_ptr(), buffer.len() as u32, 0) };
    if cr != CR_SUCCESS {
        return None;
    }
    let len = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// A device node's property, if it is set and has the expected type.
pub fn devnode_property(devinst: u32, key: &DEVPROPKEY, expected: DEVPROPTYPE) -> Option<Vec<u8>> {
    devnode_property_any(devinst, key)
        .filter(|(kind, _)| *kind == expected)
        .map(|(_, bytes)| bytes)
}

/// A device node's property and its type, whatever the type, if it is set.
pub fn devnode_property_any(devinst: u32, key: &DEVPROPKEY) -> Option<(DEVPROPTYPE, Vec<u8>)> {
    let mut kind: DEVPROPTYPE = 0;
    let mut size = 0u32;
    // Ask for the size first. A property that isn't set gives CR_NO_SUCH_VALUE.
    // SAFETY: a null buffer with size 0 is the documented way to ask for the size.
    let cr = unsafe {
        CM_Get_DevNode_PropertyW(devinst, key, &mut kind, std::ptr::null_mut(), &mut size, 0)
    };
    if cr != CR_BUFFER_SMALL || size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    // SAFETY: `buffer` holds `size` bytes, the size the call was given.
    let cr = unsafe {
        CM_Get_DevNode_PropertyW(devinst, key, &mut kind, buffer.as_mut_ptr(), &mut size, 0)
    };
    if cr != CR_SUCCESS {
        return None;
    }
    buffer.truncate(size as usize);
    Some((kind, buffer))
}

/// The result of one `DevGetObjects` call, freed on drop.
pub struct Objects {
    count: u32,
    list: *const DEV_OBJECT,
}

impl Objects {
    pub fn query(
        kind: DEV_OBJECT_TYPE,
        properties: &[DEVPROPKEY],
        filter: &[DEVPROP_FILTER_EXPRESSION],
    ) -> Result<Self, String> {
        let requested: Vec<DEVPROPCOMPKEY> = properties.iter().map(|&k| compkey(k)).collect();
        // No filter is a null pointer, rather than an empty slice's dangling one.
        let filter_ptr = if filter.is_empty() {
            std::ptr::null()
        } else {
            filter.as_ptr()
        };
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
                filter_ptr,
                &mut count,
                &mut list,
            )
        };
        if hr < 0 {
            return Err(format!("DevGetObjects failed: 0x{:08X}", hr as u32));
        }
        Ok(Self { count, list })
    }

    pub fn iter(&self) -> impl Iterator<Item = &DEV_OBJECT> {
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
pub fn equals<T>(key: DEVPROPKEY, kind: DEVPROPTYPE, value: &T) -> DEVPROP_FILTER_EXPRESSION {
    clause(
        DEVPROP_OPERATOR_EQUALS,
        key,
        kind,
        value as *const T as *mut c_void,
        size_of::<T>(),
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

/// `s` as NUL-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `"CreateFileW failed (error 5)"`, from the calling thread's last error.
pub fn last_error(what: &str) -> String {
    // SAFETY: plain call.
    let code = unsafe { GetLastError() };
    format!("{what} failed (error {code})")
}

pub fn object_id(object: &DEV_OBJECT) -> String {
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
fn prop_bytes<'a>(object: &'a DEV_OBJECT, key: &DEVPROPKEY, kind: DEVPROPTYPE) -> Option<&'a [u8]> {
    any_prop(object, key)
        .filter(|(found, bytes)| *found == kind && !bytes.is_empty())
        .map(|(_, bytes)| bytes)
}

/// The property and its type, whatever the type, if the object has it. An empty
/// value (`DEVPROP_TYPE_EMPTY`, no bytes) comes back as it is.
pub fn any_prop<'a>(object: &'a DEV_OBJECT, key: &DEVPROPKEY) -> Option<(DEVPROPTYPE, &'a [u8])> {
    if object.pProperties.is_null() {
        return None;
    }
    // SAFETY: `cPropertyCount` properties at `pProperties`, owned by the list.
    let properties =
        unsafe { std::slice::from_raw_parts(object.pProperties, object.cPropertyCount as usize) };
    let property = properties.iter().find(|p| same_key(&p.CompKey.Key, key))?;
    if property.Buffer.is_null() || property.BufferSize == 0 {
        return Some((property.Type, &[]));
    }
    // SAFETY: `BufferSize` bytes at `Buffer`, owned by the list.
    Some((property.Type, unsafe {
        std::slice::from_raw_parts(property.Buffer as *const u8, property.BufferSize as usize)
    }))
}

pub fn u16_prop(object: &DEV_OBJECT, key: &DEVPROPKEY) -> Option<u16> {
    match prop_bytes(object, key, DEVPROP_TYPE_UINT16)? {
        [low, high, ..] => Some(u16::from_le_bytes([*low, *high])),
        _ => None,
    }
}

pub fn bool_prop(object: &DEV_OBJECT, key: &DEVPROPKEY) -> Option<bool> {
    // DEVPROP_FALSE is 0, DEVPROP_TRUE is 0xFF.
    prop_bytes(object, key, DEVPROP_TYPE_BOOLEAN).map(|b| b[0] != 0)
}

pub fn string_prop(object: &DEV_OBJECT, key: &DEVPROPKEY) -> Option<String> {
    text(prop_bytes(object, key, DEVPROP_TYPE_STRING)?)
}

/// A `DEVPROP_TYPE_STRING` value (UTF-16LE, NUL-terminated); `None` if blank.
pub fn text(bytes: &[u8]) -> Option<String> {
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
