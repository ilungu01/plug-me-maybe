//! Plain data shared by the backends, the monitor, the tray and the frontend.
//!
//! Everything the frontend sees is serialized with camelCase keys; `ui/shared.js`
//! (phase 4) mirrors these shapes.

use std::collections::BTreeMap;

use serde::Serialize;

/// Component ignored by [`Device::effective_battery`]: a flat earbud case doesn't
/// switch the earbuds off, so it must not trigger alerts.
pub const CASE_COMPONENT: &str = "Case";

/// One Bluetooth device as reported by a backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// Stable id. The MAC address (`AA:BB:CC:DD:EE:FF`) where the OS exposes it, so
    /// the same physical device merges across sources.
    pub id: String,
    pub name: String,
    /// Main battery level in percent, if the device reports one.
    pub battery: Option<u8>,
    /// Named sub-batteries, e.g. `Left`, `Right`, `Case` for earbuds.
    pub components: BTreeMap<String, u8>,
    /// Which backend produced it (`bluez`, `windows`, `iokit`, `demo`, …).
    pub source: &'static str,
}

impl Device {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        battery: Option<u8>,
        source: &'static str,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            battery,
            components: BTreeMap::new(),
            source,
        }
    }

    /// Builder-style helper to add a component level.
    pub fn with_component(mut self, name: impl Into<String>, level: u8) -> Self {
        self.components.insert(name.into(), level);
        self
    }

    /// The level that decides alerts: the minimum of the main level and every
    /// component except the case (with earbuds, the weakest bud dies first).
    /// `None` when nothing is known; such a device gets no alerts.
    pub fn effective_battery(&self) -> Option<u8> {
        self.components
            .iter()
            .filter(|(name, _)| !name.eq_ignore_ascii_case(CASE_COMPONENT))
            .map(|(_, &level)| level)
            .chain(self.battery)
            .min()
    }
}

/// Severity of a battery level. Ordered: `Ok < Low < Critical`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Ok,
    Low,
    Critical,
}

/// The two alert thresholds, in percent. `critical < low` is guaranteed by
/// [`crate::settings::Settings`] validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thresholds {
    pub low: u8,
    pub critical: u8,
}

impl Thresholds {
    /// `Critical` if ≤ critical, else `Low` if ≤ low, else `Ok`.
    pub fn level(&self, battery: u8) -> Level {
        if battery <= self.critical {
            Level::Critical
        } else if battery <= self.low {
            Level::Low
        } else {
            Level::Ok
        }
    }
}

/// An alert the monitor decided to raise.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Alert {
    pub device_id: String,
    pub device_name: String,
    pub level: Level,
    /// The effective battery level that triggered the alert.
    pub battery: u8,
    /// Estimated minutes until the device switches off, if an estimate exists.
    pub minutes_left: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const TH: Thresholds = Thresholds {
        low: 20,
        critical: 10,
    };

    #[test]
    fn effective_battery_uses_main_level() {
        let d = Device::new("a", "Mouse", Some(42), "test");
        assert_eq!(d.effective_battery(), Some(42));
    }

    #[test]
    fn effective_battery_is_minimum_of_main_and_components() {
        let d = Device::new("a", "Headset", Some(60), "test").with_component("Left", 35);
        assert_eq!(d.effective_battery(), Some(35));
    }

    #[test]
    fn effective_battery_ignores_the_case() {
        let d = Device::new("a", "Earbuds", None, "test")
            .with_component("Left", 26)
            .with_component("Right", 22)
            .with_component("Case", 3);
        assert_eq!(d.effective_battery(), Some(22));
    }

    #[test]
    fn effective_battery_ignores_the_case_in_any_letter_case() {
        let d = Device::new("a", "Earbuds", Some(50), "test").with_component("case", 1);
        assert_eq!(d.effective_battery(), Some(50));
    }

    #[test]
    fn effective_battery_unknown_without_levels() {
        let only_case = Device::new("a", "Earbuds", None, "test").with_component("Case", 40);
        assert_eq!(only_case.effective_battery(), None);
        assert_eq!(
            Device::new("b", "Speaker", None, "test").effective_battery(),
            None
        );
    }

    #[test]
    fn levels_classify_at_boundaries() {
        assert_eq!(TH.level(100), Level::Ok);
        assert_eq!(TH.level(21), Level::Ok);
        assert_eq!(TH.level(20), Level::Low);
        assert_eq!(TH.level(11), Level::Low);
        assert_eq!(TH.level(10), Level::Critical);
        assert_eq!(TH.level(0), Level::Critical);
    }

    #[test]
    fn levels_are_ordered() {
        assert!(Level::Ok < Level::Low && Level::Low < Level::Critical);
    }

    #[test]
    fn serializes_with_camel_case_and_lowercase_levels() {
        let alert = Alert {
            device_id: "AA".into(),
            device_name: "Mouse".into(),
            level: Level::Critical,
            battery: 8,
            minutes_left: None,
        };
        let json = serde_json::to_value(&alert).unwrap();
        assert_eq!(json["deviceId"], "AA");
        assert_eq!(json["level"], "critical");
        assert!(json["minutesLeft"].is_null());
    }
}
