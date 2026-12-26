//! Linux sysfs reads the sources share: folders and files, a HID device's
//! power_supply and `uevent`, and which failures are worth a log line. Everything here
//! is readable without root or udev rules.
//!
//! The USB source reads the HID devices on each USB device's interfaces
//! (`usb/linux.rs`); the Bluetooth source reads the batteries of Bluetooth HID devices
//! (`linux.rs`).

use std::io;
use std::path::{Path, PathBuf};

use super::usb::PowerSupply;

/// The folders in `folder`, by name; none if it is gone.
pub fn folders(folder: &Path, problems: &mut Vec<String>) -> Vec<(String, PathBuf)> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) => {
            note(problems, "a list of HID devices", &e);
            return Vec::new();
        }
    };
    let mut found: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .collect();
    found.sort();
    found
}

/// A file's bytes; none if it can't be read.
pub fn read(path: &Path, what: &str, problems: &mut Vec<String>) -> Option<Vec<u8>> {
    std::fs::read(path)
        .inspect_err(|e| note(problems, what, e))
        .ok()
}

/// Notes a failed read, unless the file is simply gone, has no value now (`ENODATA`,
/// as a battery that hasn't reported yet answers) or its device left (`ENODEV`). The
/// message names no path: a power_supply folder's name can hold a device's address.
pub fn note(problems: &mut Vec<String>, what: &str, e: &io::Error) {
    const ENODEV: i32 = 19;
    const ENODATA: i32 = 61;
    let expected =
        e.kind() == io::ErrorKind::NotFound || matches!(e.raw_os_error(), Some(ENODEV | ENODATA));
    let message = format!("couldn't read {what} ({e})");
    if !expected && !problems.contains(&message) {
        problems.push(message);
    }
}

/// `BBBB:VVVV:PPPP.NNNN` on `bus` (`0003` USB, `0005` Bluetooth), as the HID core
/// names its devices.
pub fn is_hid_device(name: &str, bus: &str) -> bool {
    let hex = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_hexdigit());
    let mut parts = name.split(':');
    let (Some(found), Some(vendor), Some(rest), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some((product, counter)) = rest.split_once('.') else {
        return false;
    };
    found == bus
        && vendor.len() == 4
        && product.len() == 4
        && [vendor, product, counter].into_iter().all(hex)
}

/// The values of `keys` in a HID device's `uevent`, in the order of `keys` (`None`
/// for a key it lacks); nothing if the file can't be read. Only the keys asked for
/// are kept: `HID_UNIQ` can hold a serial number or an address.
pub fn uevent(
    folder: &Path,
    keys: &[&str],
    problems: &mut Vec<String>,
) -> Option<Vec<Option<String>>> {
    let bytes = read(&folder.join("uevent"), "a HID device's details", problems)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut values = vec![None; keys.len()];
    for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
        if let Some(i) = keys.iter().position(|wanted| *wanted == key) {
            values[i] = Some(value.trim().to_owned());
        }
    }
    Some(values)
}

/// The HID device's power_supply: the first, by name, whose scope is "Device" (or
/// that doesn't say) and whose battery is there.
pub fn power_supply(folder: &Path, problems: &mut Vec<String>) -> Option<PowerSupply> {
    folders(&folder.join("power_supply"), problems)
        .into_iter()
        .find_map(|(_, supply)| {
            let mut attribute = |name: &str| {
                read(&supply.join(name), "a battery level", problems)
                    .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
            };
            if attribute("scope").is_some_and(|scope| scope != "Device")
                || attribute("present").as_deref() == Some("0")
            {
                return None;
            }
            Some(PowerSupply {
                online: match attribute("online").as_deref() {
                    Some("1") => Some(true),
                    Some("0") => Some(false),
                    _ => None,
                },
                capacity: attribute("capacity")
                    .and_then(|text| text.parse::<u32>().ok())
                    .map(|capacity| capacity.min(100) as u8),
                level: attribute("capacity_level").filter(|level| !level.is_empty()),
                model_name: attribute("model_name").filter(|name| !name.is_empty()),
                status: attribute("status").filter(|status| !status.is_empty()),
            })
        })
}

/// A sysfs-like folder for tests, removed on drop.
#[cfg(test)]
pub struct Fixture(pub PathBuf);

#[cfg(test)]
impl Fixture {
    /// A folder with these files (folders made as needed); a path ending in `/` is an
    /// empty folder. `name` only labels the folder: a counter makes each one unique, so
    /// tests that build the same tree can run at the same time.
    pub fn files(name: &str, files: &[(&str, &[u8])]) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "plug-me-maybe-sysfs-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (path, bytes) in files {
            let path = root.join(path);
            if path.to_string_lossy().ends_with('/') {
                std::fs::create_dir_all(&path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, bytes).unwrap();
            }
        }
        Self(root)
    }
}

#[cfg(test)]
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unexpected_failures_are_noted() {
        let mut problems = Vec::new();
        for gone in [
            io::Error::from(io::ErrorKind::NotFound),
            io::Error::from_raw_os_error(19),
            io::Error::from_raw_os_error(61),
        ] {
            note(&mut problems, "a battery level", &gone);
        }
        assert!(problems.is_empty());
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        note(&mut problems, "a HID report descriptor", &denied);
        note(&mut problems, "a HID report descriptor", &denied);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("couldn't read a HID report descriptor ("));
    }

    #[test]
    fn hid_device_names_parse() {
        assert!(is_hid_device("0003:046D:C52B.0003", "0003"));
        assert!(is_hid_device("0003:046d:c52b.000A", "0003"));
        assert!(is_hid_device("0003:046D:C52B.10000", "0003"));
        assert!(is_hid_device("0005:054C:0CE6.0001", "0005"));
        assert!(!is_hid_device("0005:054C:0CE6.0001", "0003"), "Bluetooth");
        assert!(!is_hid_device("0003:046D:C52B.0003", "0005"), "USB");
        assert!(!is_hid_device("0018:04F3:3140.0001", "0003"), "I2C");
        assert!(!is_hid_device("hidraw", "0003"));
        assert!(!is_hid_device("power_supply", "0003"));
        assert!(!is_hid_device("0003:046D:C52B", "0003"));
        assert!(!is_hid_device("0003:046D:C52B.000X", "0003"));
        assert!(!is_hid_device("0003:46D:C52B.0003", "0003"));
        assert!(!is_hid_device("0003:046D:C52B:0003.1", "0003"));
    }

    #[test]
    fn uevent_gives_only_the_keys_asked_for() {
        let sysfs = Fixture::files(
            "uevent",
            &[(
                "dev/uevent",
                b"DRIVER=hid-generic\nHID_ID=0005:0000054C:00000CE6\n\
                  HID_NAME=Wireless Controller\nHID_UNIQ=aa:bb:cc:dd:ee:ff\n",
            )],
        );
        let dev = sysfs.0.join("dev");
        let mut problems = Vec::new();
        assert_eq!(
            uevent(&dev, &["HID_NAME", "HID_PHYS", "HID_ID"], &mut problems),
            Some(vec![
                Some("Wireless Controller".into()),
                None,
                Some("0005:0000054C:00000CE6".into())
            ])
        );
        assert_eq!(
            uevent(&sysfs.0.join("gone"), &["HID_ID"], &mut problems),
            None
        );
        assert!(problems.is_empty());
    }

    #[test]
    fn power_supplies_count_with_a_device_scope_and_a_battery() {
        let sysfs = Fixture::files(
            "supply",
            &[
                ("a/power_supply/1/scope", b"System\n"),
                ("a/power_supply/1/capacity", b"5\n"),
                ("a/power_supply/2/present", b"0\n"),
                ("a/power_supply/2/capacity", b"6\n"),
                ("a/power_supply/3/scope", b"Device\n"),
                ("a/power_supply/3/online", b"1\n"),
                ("a/power_supply/3/capacity", b"250\n"),
                ("a/power_supply/3/model_name", b"  \n"),
                ("a/power_supply/3/status", b"Full\n"),
                ("b/power_supply/x/capacity_level", b"Low\n"),
                ("b/power_supply/x/online", b"0\n"),
                ("c/", b""),
            ],
        );
        let mut problems = Vec::new();
        let a = power_supply(&sysfs.0.join("a"), &mut problems);
        assert_eq!(
            a,
            Some(PowerSupply {
                online: Some(true),
                capacity: Some(100),
                level: None,
                model_name: None,
                status: Some("Full".into()),
            })
        );
        let b = power_supply(&sysfs.0.join("b"), &mut problems).unwrap();
        assert_eq!((b.online, b.capacity), (Some(false), None));
        assert_eq!(b.level.as_deref(), Some("Low"));
        assert_eq!(power_supply(&sysfs.0.join("c"), &mut problems), None);
        assert_eq!(power_supply(&sysfs.0.join("none"), &mut problems), None);
        assert!(problems.is_empty(), "{problems:?}");
    }
}
