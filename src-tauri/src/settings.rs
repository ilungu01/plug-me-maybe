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
    /// macOS only: read AirPods/Beats levels with the (expensive, rate-limited)
    /// `system_profiler` call.
    pub macos_system_profiler: bool,
    /// List built-in devices too (a laptop's own camera, keyboard…).
    pub show_built_in: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            low_threshold: 20,
            critical_threshold: 10,
            interval_secs: 120,
            notifications: true,
            popup: true,
            macos_system_profiler: true,
            show_built_in: false,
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
            macos_system_profiler: flag("macosSystemProfiler", d.macos_system_profiler),
            show_built_in: flag("showBuiltIn", d.show_built_in),
        }
    }

    /// Parses settings JSON; anything that isn't valid JSON gives the defaults.
    pub fn from_json(json: &str) -> Self {
        serde_json::from_str::<Value>(json)
            .map_or_else(|_| Self::default(), |v| Self::from_value(&v))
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
        assert!(s.notifications && s.popup && s.macos_system_profiler);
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
                "macosSystemProfiler": true,
                "showBuiltIn": false,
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
            macos_system_profiler: false,
            show_built_in: true,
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
            macos_system_profiler: true,
            show_built_in: true,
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
