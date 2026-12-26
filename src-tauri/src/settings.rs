//! User settings: defaults, validation, and a hand-written JSON file in the app's
//! config folder (no store plugin).
//!
//! Loading is lenient: a missing or corrupt file gives the defaults, unknown keys are
//! ignored, and a bad value only resets or clamps that one field. The same rules apply
//! when the frontend sends settings, because `Deserialize` goes through
//! [`Settings::from_value`].

use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::model::Thresholds;

pub const FILE_NAME: &str = "settings.json";

pub const LOW_RANGE: RangeInclusive<u8> = 2..=95;
pub const CRITICAL_RANGE: RangeInclusive<u8> = 1..=94;
pub const INTERVAL_RANGE: RangeInclusive<u32> = 30..=900;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Low alert at or below this percentage.
    pub low_threshold: u8,
    /// Critical alert (notification + card) at or below this percentage. Always < low.
    pub critical_threshold: u8,
    /// Seconds between polls when the backend has no change events.
    pub interval_secs: u32,
    /// Show native system notifications.
    pub notifications: bool,
    /// Show the on-screen card for critical alerts.
    pub popup: bool,
    /// Let the pill say for a few seconds which battery turned low or critical, or
    /// started charging.
    pub pill_moments: bool,
    /// List built-in devices too (a laptop's own camera, keyboard…).
    pub show_built_in: bool,
    /// The ids of the devices whose warnings are off (their device page's switch).
    pub muted_devices: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            low_threshold: 20,
            critical_threshold: 10,
            interval_secs: 120,
            notifications: true,
            popup: true,
            pill_moments: true,
            show_built_in: false,
            muted_devices: Vec::new(),
        }
    }
}

impl Settings {
    /// Builds settings from any JSON value. Missing or mistyped fields get their
    /// default, numbers are rounded and clamped, and `critical < low` is enforced
    /// by lowering the critical threshold.
    pub fn from_value(value: &Value) -> Self {
        let d = Self::default();
        let field = |key: &str| value.get(key);
        let number = |key: &str| field(key).and_then(Value::as_f64).filter(|n| n.is_finite());
        let flag =
            |key: &str, default: bool| field(key).and_then(Value::as_bool).unwrap_or(default);

        let low = number("lowThreshold").map_or(d.low_threshold, |n| clamp_u8(n, &LOW_RANGE));
        let critical = number("criticalThreshold")
            .map_or(d.critical_threshold, |n| clamp_u8(n, &CRITICAL_RANGE));
        let interval_secs = number("intervalSecs").map_or(d.interval_secs, |n| {
            n.round().clamp(
                f64::from(*INTERVAL_RANGE.start()),
                f64::from(*INTERVAL_RANGE.end()),
            ) as u32
        });

        Self {
            low_threshold: low,
            // LOW_RANGE starts at 2, so `low - 1` is always a valid critical value.
            critical_threshold: critical.min(low - 1),
            interval_secs,
            notifications: flag("notifications", d.notifications),
            popup: flag("popup", d.popup),
            pill_moments: flag("pillMoments", d.pill_moments),
            show_built_in: flag("showBuiltIn", d.show_built_in),
            muted_devices: field("mutedDevices")
                .and_then(Value::as_array)
                .map(|ids| device_ids(ids))
                .unwrap_or_default(),
        }
    }

    /// Parses settings JSON; anything that isn't valid JSON gives the defaults.
    pub fn from_json(json: &str) -> Self {
        serde_json::from_str::<Value>(json)
            .map_or_else(|_| Self::default(), |v| Self::from_value(&v))
    }

    /// Turns a device's warnings off (`muted`) or back on. An id the list couldn't
    /// keep is ignored; past [`MAX_MUTED`], the oldest goes.
    pub fn set_muted(&mut self, id: &str, muted: bool) {
        self.muted_devices.retain(|known| known != id);
        if muted && !id.trim().is_empty() && id.len() <= MAX_ID_LEN {
            if self.muted_devices.len() == MAX_MUTED {
                self.muted_devices.remove(0);
            }
            self.muted_devices.push(id.to_owned());
        }
    }

    pub fn thresholds(&self) -> Thresholds {
        Thresholds {
            low: self.low_threshold,
            critical: self.critical_threshold,
        }
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Value::deserialize(deserializer).map(|v| Self::from_value(&v))
    }
}

/// At most this many muted devices, each id at most this long: a bad file stays small.
const MAX_MUTED: usize = 256;
const MAX_ID_LEN: usize = 256;

/// The strings among `ids`, without blanks, overlong ones or repeats, in order.
fn device_ids(ids: &[Value]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    ids.iter()
        .filter_map(Value::as_str)
        .filter(|id| !id.trim().is_empty() && id.len() <= MAX_ID_LEN)
        .filter(|id| seen.insert(*id))
        .take(MAX_MUTED)
        .map(str::to_owned)
        .collect()
}

fn clamp_u8(n: f64, range: &RangeInclusive<u8>) -> u8 {
    n.round()
        .clamp(f64::from(*range.start()), f64::from(*range.end())) as u8
}

/// The settings file inside the given config folder (Tauri's `app_config_dir()`).
pub fn path_in(config_dir: &Path) -> PathBuf {
    config_dir.join(FILE_NAME)
}

/// Reads settings from `path`. A missing file is normal on first run; an unreadable
/// or corrupt one is reported and replaced by the defaults.
pub fn load(path: &Path) -> Settings {
    match fs::read_to_string(path) {
        Ok(json) => {
            if serde_json::from_str::<Value>(&json).is_err() {
                eprintln!(
                    "settings: {} is not valid JSON, using defaults",
                    path.display()
                );
            }
            Settings::from_json(&json)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Settings::default(),
        Err(e) => {
            eprintln!(
                "settings: cannot read {}: {e}, using defaults",
                path.display()
            );
            Settings::default()
        }
    }
}

/// Writes settings to `path`, creating the folder if needed. Writes a temp file and
/// renames it so a crash mid-write never leaves a truncated file.
pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(settings)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use serde_json::json;

    use super::*;

    /// A fresh, empty folder under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("plug-me-maybe-test-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn defaults_match_the_plan() {
        let s = Settings::default();
        assert_eq!(s.low_threshold, 20);
        assert_eq!(s.critical_threshold, 10);
        assert_eq!(s.interval_secs, 120);
        assert!(s.notifications && s.popup && s.pill_moments);
        assert!(!s.show_built_in);
        assert_eq!(
            s.thresholds(),
            Thresholds {
                low: 20,
                critical: 10
            }
        );
    }

    #[test]
    fn muted_devices_keep_only_sensible_ids() {
        let s = Settings::from_value(&json!({
            "mutedDevices": ["AA", "", "  ", 7, null, "AA", "usb:1", "x".repeat(300)],
        }));
        assert_eq!(s.muted_devices, ["AA", "usb:1"]);
        let many: Vec<String> = (0..300).map(|i| format!("id{i}")).collect();
        let s = Settings::from_value(&json!({ "mutedDevices": many }));
        assert_eq!(s.muted_devices.len(), 256);
        assert!(
            Settings::from_value(&json!({ "mutedDevices": "AA" }))
                .muted_devices
                .is_empty()
        );
    }

    #[test]
    fn a_device_is_muted_and_unmuted_once() {
        let mut s = Settings::default();
        s.set_muted("AA", true);
        s.set_muted("BB", true);
        s.set_muted("AA", true);
        assert_eq!(s.muted_devices, ["BB", "AA"]);
        s.set_muted("BB", false);
        s.set_muted("CC", false);
        assert_eq!(s.muted_devices, ["AA"]);
        s.set_muted(" ", true);
        s.set_muted(&"x".repeat(300), true);
        assert_eq!(s.muted_devices, ["AA"]);
        for i in 0..300 {
            s.set_muted(&format!("id{i}"), true);
        }
        assert_eq!(s.muted_devices.len(), 256);
        assert_eq!(s.muted_devices.last().map(String::as_str), Some("id299"));
    }

    #[test]
    fn empty_object_gives_defaults() {
        assert_eq!(Settings::from_json("{}"), Settings::default());
    }

    #[test]
    fn invalid_json_gives_defaults() {
        assert_eq!(Settings::from_json("not json"), Settings::default());
        assert_eq!(Settings::from_json("[1, 2]"), Settings::default());
        assert_eq!(Settings::from_json("null"), Settings::default());
    }

    #[test]
    fn serializes_with_camel_case_keys() {
        let v = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(
            v,
            json!({
                "lowThreshold": 20,
                "criticalThreshold": 10,
                "intervalSecs": 120,
                "notifications": true,
                "popup": true,
                "pillMoments": true,
                "showBuiltIn": false,
                "mutedDevices": [],
            })
        );
    }

    #[test]
    fn round_trips_through_json() {
        let s = Settings {
            low_threshold: 30,
            critical_threshold: 12,
            interval_secs: 300,
            notifications: false,
            popup: true,
            pill_moments: false,
            show_built_in: true,
            muted_devices: vec!["AA:BB:CC:DD:EE:01".into(), "usb:046D:C52B@1-2".into()],
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let s = Settings::from_value(&json!({
            "lowThreshold": 300,
            "criticalThreshold": -5,
            "intervalSecs": 5,
        }));
        assert_eq!(s.low_threshold, 95);
        assert_eq!(s.critical_threshold, 1);
        assert_eq!(s.interval_secs, 30);

        let s = Settings::from_value(&json!({ "intervalSecs": 100_000, "lowThreshold": 0 }));
        assert_eq!(s.interval_secs, 900);
        assert_eq!(s.low_threshold, 2);
        assert_eq!(s.critical_threshold, 1); // lowered to stay below low
    }

    #[test]
    fn fractional_numbers_are_rounded() {
        let s = Settings::from_value(&json!({ "lowThreshold": 24.6, "intervalSecs": 59.4 }));
        assert_eq!(s.low_threshold, 25);
        assert_eq!(s.interval_secs, 59);
    }

    #[test]
    fn critical_is_kept_below_low() {
        let s = Settings::from_value(&json!({ "lowThreshold": 15, "criticalThreshold": 15 }));
        assert_eq!((s.low_threshold, s.critical_threshold), (15, 14));
        let s = Settings::from_value(&json!({ "lowThreshold": 15, "criticalThreshold": 40 }));
        assert_eq!((s.low_threshold, s.critical_threshold), (15, 14));
        let s = Settings::from_value(&json!({ "lowThreshold": 5 }));
        assert_eq!((s.low_threshold, s.critical_threshold), (5, 4));
    }

    #[test]
    fn wrong_types_reset_only_that_field() {
        let s = Settings::from_value(&json!({
            "lowThreshold": "25",
            "criticalThreshold": 7,
            "notifications": "no",
            "popup": false,
            "intervalSecs": null,
            "showBuiltIn": 1,
        }));
        assert_eq!(s.low_threshold, 20);
        assert_eq!(s.critical_threshold, 7);
        assert!(s.notifications);
        assert!(!s.popup);
        assert_eq!(s.interval_secs, 120);
        assert!(!s.show_built_in);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let s = Settings::from_value(&json!({ "lowThreshold": 30, "theme": "dark", "v": 2 }));
        assert_eq!(
            s,
            Settings {
                low_threshold: 30,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn deserialize_applies_the_same_rules() {
        let s: Settings = serde_json::from_str(r#"{"lowThreshold": 999, "x": 1}"#).unwrap();
        assert_eq!(s.low_threshold, 95);
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = TempDir::new();
        let path = path_in(&dir.0.join("nested"));
        let s = Settings {
            low_threshold: 25,
            critical_threshold: 5,
            interval_secs: 60,
            notifications: false,
            popup: false,
            pill_moments: false,
            show_built_in: true,
            muted_devices: vec!["AA:BB:CC:DD:EE:01".into()],
        };
        save(&path, &s).unwrap();
        assert_eq!(load(&path), s);
        assert!(!path.with_extension("json.tmp").exists());

        let updated = Settings { popup: true, ..s };
        save(&path, &updated).unwrap();
        assert_eq!(load(&path), updated);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = TempDir::new();
        assert_eq!(load(&path_in(&dir.0)), Settings::default());
    }

    #[test]
    fn corrupt_file_gives_defaults() {
        let dir = TempDir::new();
        fs::create_dir_all(&dir.0).unwrap();
        let path = path_in(&dir.0);
        fs::write(&path, "{ truncated").unwrap();
        assert_eq!(load(&path), Settings::default());
    }

    #[test]
    fn partial_file_keeps_defaults_for_the_rest() {
        let dir = TempDir::new();
        fs::create_dir_all(&dir.0).unwrap();
        let path = path_in(&dir.0);
        fs::write(&path, r#"{ "intervalSecs": 600 }"#).unwrap();
        assert_eq!(
            load(&path),
            Settings {
                interval_secs: 600,
                ..Settings::default()
            }
        );
    }
}
