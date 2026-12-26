//! Plain data shared by the backends, the monitor, the tray and the frontend.
//!
//! Everything the frontend sees is serialized with camelCase keys; `ui/shared.js`
//! mirrors these shapes.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::monitor::format_time_left;

/// Component ignored by [`Device::effective_battery`]: a flat earbud case doesn't
/// switch the earbuds off, so it must not trigger alerts.
pub const CASE_COMPONENT: &str = "Case";

/// How a device is connected. The order is the order of the sections: USB first, the
/// order the user named them in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Usb,
    Bluetooth,
}

/// What a device is. A device can be several things (a webcam with a microphone);
/// the order here is the order they are listed in, and the first one picks the island's
/// icon, so a camera comes before the audio kinds it carries. `ui/shared.js` has the
/// labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Mouse,
    Keyboard,
    Keypad,
    Touchpad,
    PenTablet,
    Gamepad,
    Joystick,
    Remote,
    Webcam,
    Camera,
    Headset,
    Headphones,
    Earbuds,
    Speaker,
    Microphone,
    Audio,
    Storage,
    Printer,
    Scanner,
    Phone,
    Computer,
    Watch,
    NetworkAdapter,
    SecurityKey,
    CardReader,
    Serial,
    Display,
}

impl Kind {
    /// The word the tray menu shows; `KIND_LABELS` in `ui/shared.js` has the same ones.
    pub fn label(self) -> &'static str {
        match self {
            Self::Mouse => "mouse",
            Self::Keyboard => "keyboard",
            Self::Keypad => "keypad",
            Self::Touchpad => "touchpad",
            Self::PenTablet => "pen tablet",
            Self::Gamepad => "game controller",
            Self::Joystick => "joystick",
            Self::Remote => "remote",
            Self::Headset => "headset",
            Self::Headphones => "headphones",
            Self::Earbuds => "earbuds",
            Self::Speaker => "speaker",
            Self::Microphone => "microphone",
            Self::Audio => "audio",
            Self::Webcam => "webcam",
            Self::Camera => "camera",
            Self::Storage => "storage",
            Self::Printer => "printer",
            Self::Scanner => "scanner",
            Self::Phone => "phone",
            Self::Computer => "computer",
            Self::Watch => "watch",
            Self::NetworkAdapter => "network adapter",
            Self::SecurityKey => "security key",
            Self::CardReader => "card reader",
            Self::Serial => "serial device",
            Self::Display => "display",
        }
    }
}

/// A battery level reported only as a word, not a percentage (Linux
/// `capacity_level`, used by some Logitech devices).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Coarse {
    Critical,
    Low,
    Normal,
    High,
    Full,
}

impl Coarse {
    /// The percentage the monitor and the order use for it. The device's own "Low" and
    /// "Critical" land exactly on the user's thresholds, so they raise the alerts
    /// whatever the thresholds are; the other words never do (PLAN §3.1).
    pub fn percent(self, th: Thresholds) -> u8 {
        match self {
            Self::Critical => th.critical,
            Self::Low => th.low,
            Self::Normal | Self::High | Self::Full => 100,
        }
    }

    /// "Critical", "Low", "Normal", "High" or "Full".
    pub fn word(self) -> &'static str {
        match self {
            Self::Critical => "Critical",
            Self::Low => "Low",
            Self::Normal => "Normal",
            Self::High => "High",
            Self::Full => "Full",
        }
    }
}

/// What a device says about charging, when it says anything. For a device that says
/// nothing, the monitor infers [`Charge::Charging`] from a rising level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Charge {
    /// Taking a charge.
    Charging,
    /// On power, and full.
    Full,
    /// Running on its battery, or on power without charging.
    NotCharging,
}

/// One device as a source reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// Stable id: it keys the monitor's state and the alert card's window label. The
    /// MAC address (`AA:BB:CC:DD:EE:FF`) where the OS exposes it, so the same device
    /// merges across sources. PLAN §3.1 lists the other forms; none holds a serial.
    pub id: String,
    /// The name the OS shows for it.
    pub name: String,
    pub transport: Transport,
    /// What it is, in [`Kind`] order without duplicates; empty when unknown.
    pub kinds: Vec<Kind>,
    /// A wireless receiver (dongle).
    pub receiver: bool,
    /// The receiver it connects through: that device's id, or a `usb:VVVV:PPPP` hint
    /// that the merge resolves to the first listed USB device with that VID:PID.
    pub parent: Option<String>,
    /// Main battery level in percent, if the device reports one.
    pub battery: Option<u8>,
    /// A level reported only as a word; only when there is no percentage.
    pub coarse: Option<Coarse>,
    /// Named sub-batteries, e.g. `Left`, `Right`, `Case` for earbuds.
    pub components: BTreeMap<String, u8>,
    /// What it says about charging; `None` when it says nothing. Not sent to the
    /// frontend: [`DeviceView::charge`] is what it shows.
    #[serde(skip)]
    pub charge: Option<Charge>,
    /// Which backend produced it (`bluez`, `windows`, `hedgehog-case`, `iokit`, `demo`, …).
    pub source: &'static str,
}

impl Device {
    /// A Bluetooth device with no kinds yet; the builder methods below add the rest.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        battery: Option<u8>,
        source: &'static str,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            transport: Transport::Bluetooth,
            kinds: Vec::new(),
            receiver: false,
            parent: None,
            battery,
            coarse: None,
            components: BTreeMap::new(),
            charge: None,
            source,
        }
    }

    /// Connected over USB (or through a USB receiver) rather than Bluetooth.
    pub fn usb(mut self) -> Self {
        self.transport = Transport::Usb;
        self
    }

    /// Adds a kind.
    pub fn kind(self, kind: Kind) -> Self {
        self.kinds([kind])
    }

    /// Adds kinds, keeping [`Kind`] order without duplicates.
    pub fn kinds(mut self, kinds: impl IntoIterator<Item = Kind>) -> Self {
        self.kinds.extend(kinds);
        self.kinds.sort_unstable();
        self.kinds.dedup();
        self
    }

    /// A wireless receiver (dongle).
    pub fn receiver(mut self) -> Self {
        self.receiver = true;
        self
    }

    /// Connects through the receiver with this id (or `usb:VVVV:PPPP` hint).
    pub fn parent(mut self, id: impl Into<String>) -> Self {
        self.parent = Some(id.into());
        self
    }

    /// A level reported only as a word.
    pub fn coarse(mut self, level: Coarse) -> Self {
        self.coarse = Some(level);
        self
    }

    /// What it says about charging.
    pub fn charge(mut self, charge: Charge) -> Self {
        self.charge = Some(charge);
        self
    }

    /// Builder-style helper to add a component level.
    pub fn with_component(mut self, name: impl Into<String>, level: u8) -> Self {
        self.components.insert(name.into(), level);
        self
    }

    /// "webcam, microphone"; a receiver can carry either, so "mouse or keyboard"; empty
    /// when unknown. `kindsText` in `ui/shared.js` does the same.
    pub fn kinds_text(&self) -> String {
        let labels: Vec<&str> = self.kinds.iter().map(|k| k.label()).collect();
        labels.join(if self.receiver { " or " } else { ", " })
    }

    /// Turns a coarse level into a percentage with [`Coarse::percent`], so the monitor
    /// and the order treat it like any other level. A real percentage wins: the word
    /// is then dropped.
    pub fn resolve_coarse(mut self, th: Thresholds) -> Self {
        match (self.battery, self.coarse) {
            (Some(_), Some(_)) => self.coarse = None,
            (None, Some(coarse)) => self.battery = Some(coarse.percent(th)),
            _ => {}
        }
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
    /// Set when the device reports its level only as a word: `battery` then comes from
    /// the thresholds, so the wording leaves the number out.
    pub coarse: Option<Coarse>,
    /// Estimated minutes until the device switches off, if an estimate exists.
    pub minutes_left: Option<f64>,
}

impl Alert {
    pub fn notification_title(&self) -> &'static str {
        match self.level {
            Level::Critical => "Battery critical",
            Level::Low | Level::Ok => "Battery low",
        }
    }

    /// "MX Master: 18 % — battery is getting low." or, when critical,
    /// "MX Master: 8 % — plug it in now. It will switch off in about 12 min."
    /// Without a number: "MX Keys: the battery is getting low." or
    /// "MX Keys: the battery is almost empty — plug it in now."
    pub fn notification_body(&self) -> String {
        let name = &self.device_name;
        if self.coarse.is_some() {
            return match self.level {
                Level::Critical => format!("{name}: the battery is almost empty — plug it in now."),
                Level::Low | Level::Ok => format!("{name}: the battery is getting low."),
            };
        }
        match self.level {
            Level::Critical => match self.minutes_left {
                Some(minutes) => format!(
                    "{name}: {} % — plug it in now. It will switch off in {}.",
                    self.battery,
                    format_time_left(minutes)
                ),
                None => format!("{name}: {} % — plug it in now.", self.battery),
            },
            Level::Low | Level::Ok => {
                format!("{name}: {} % — battery is getting low.", self.battery)
            }
        }
    }

    /// "Charge now: MX Master".
    pub fn card_title(&self) -> String {
        format!("Charge now: {}", self.device_name)
    }

    /// "8 % left. It will switch off in about 12 min. Plug it in now." or, without an
    /// estimate, "8 % left. It will switch off soon. Plug it in now." Without a number:
    /// "The battery is almost empty. It will switch off soon. Plug it in now."
    pub fn card_message(&self) -> String {
        let when = self.minutes_left.map_or_else(
            || "soon".to_owned(),
            |m| format!("in {}", format_time_left(m)),
        );
        let left = if self.coarse.is_some() {
            "The battery is almost empty".to_owned()
        } else {
            format!("{} % left", self.battery)
        };
        format!("{left}. It will switch off {when}. Plug it in now.")
    }
}

/// What an alert card shows: `get_alert`'s answer and the `alert-updated` payload.
/// The wording is built here so it lives in one place.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertCard {
    pub device_id: String,
    pub level: Level,
    pub battery: u8,
    pub title: String,
    pub message: String,
}

impl From<&Alert> for AlertCard {
    fn from(alert: &Alert) -> Self {
        Self {
            device_id: alert.device_id.clone(),
            level: alert.level,
            battery: alert.battery,
            title: alert.card_title(),
            message: alert.card_message(),
        }
    }
}

/// A device as the tray and the window show it: the backend's data plus what the
/// monitor derived from it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    #[serde(flatten)]
    pub device: Device,
    /// [`Device::effective_battery`].
    pub effective: Option<u8>,
    pub level: Option<Level>,
    /// Whole minutes until it switches off, once an estimate exists; never while it
    /// charges.
    pub minutes_left: Option<f64>,
    /// [`Charge::Charging`] or [`Charge::Full`] while it charges or sits full on power:
    /// as the device says, or, when it says nothing, as the monitor infers from a rising
    /// level. `None` otherwise.
    pub charge: Option<Charge>,
    /// The user turned its warnings off (Settings' `mutedDevices`).
    pub muted: bool,
    /// 1 for a device listed under its receiver, else 0. Set by [`sort_for_display`].
    pub depth: u8,
}

impl DeviceView {
    /// `inferred_charging`: the monitor's guess, for a device that says nothing.
    pub fn new(
        device: Device,
        th: Thresholds,
        minutes_left: Option<f64>,
        inferred_charging: bool,
    ) -> Self {
        let effective = device.effective_battery();
        let charge = match device.charge {
            Some(Charge::NotCharging) => None,
            Some(charge) => Some(charge),
            None => inferred_charging.then_some(Charge::Charging),
        };
        Self {
            level: effective.map(|b| th.level(b)),
            effective,
            minutes_left: minutes_left.filter(|_| charge.is_none()).map(f64::round),
            charge,
            muted: false,
            depth: 0,
            device,
        }
    }

    /// Whether it charges or sits full on power: then its level needs no warning.
    pub fn charging(&self) -> bool {
        self.charge.is_some()
    }

    /// Whether its level is one to warn about: low or critical, not charging, and not
    /// muted. The tray icon, its tooltip and the island's header go by this.
    pub fn needs_warning(&self) -> bool {
        matches!(self.level, Some(Level::Low | Level::Critical)) && !self.charging() && !self.muted
    }
}

/// The order devices are listed in (PLAN §3.1): the USB section, then Bluetooth; in
/// each, the lowest battery first, then the devices without a level, ties by name
/// (ignoring case), then id. A receiver and the devices behind it stay together,
/// placed by the lowest level among them; those devices follow it with `depth` 1, in
/// the same order. A device whose receiver isn't listed (or is itself behind a
/// receiver) is listed on its own, in its own section.
pub fn sort_for_display(views: Vec<DeviceView>) -> Vec<DeviceView> {
    // Only a device that isn't behind a receiver itself can have devices behind it.
    let roots: HashSet<String> = views
        .iter()
        .filter(|v| v.device.parent.is_none())
        .map(|v| v.device.id.clone())
        .collect();
    let mut groups: Vec<(DeviceView, Vec<DeviceView>)> = Vec::new();
    let mut behind: HashMap<String, Vec<DeviceView>> = HashMap::new();
    for view in views {
        match view.device.parent.clone() {
            Some(parent) if roots.contains(&parent) => behind.entry(parent).or_default().push(view),
            _ => groups.push((view, Vec::new())),
        }
    }
    for (top, children) in &mut groups {
        if let Some(mut found) = behind.remove(&top.device.id) {
            found.sort_by_cached_key(|v| order_key(v.effective, v));
            for child in &mut found {
                child.depth = 1;
            }
            *children = found;
        }
    }

    groups.sort_by_cached_key(|(top, children)| {
        let lowest = children
            .iter()
            .filter_map(|v| v.effective)
            .chain(top.effective)
            .min();
        (top.device.transport, order_key(lowest, top))
    });
    groups
        .into_iter()
        .flat_map(|(top, children)| std::iter::once(top).chain(children))
        .collect()
}

/// The groups of [`sort_for_display`] (a device and the ones listed under it) in one
/// list, without its sections, as the tray menu shows them (PLAN §5.3): by the lowest
/// level in each group, then the groups without one, ties by name, then id. `views`
/// must be in display order.
pub fn groups_across_sections(views: &[DeviceView]) -> Vec<&[DeviceView]> {
    let mut groups: Vec<&[DeviceView]> = views.chunk_by(|_, next| next.depth > 0).collect();
    groups.sort_by_cached_key(|group| {
        let lowest = group.iter().filter_map(|v| v.effective).min();
        order_key(lowest, &group[0])
    });
    groups
}

/// Lowest level first, no level last, then name (ignoring case), then id.
fn order_key(level: Option<u8>, view: &DeviceView) -> (bool, Option<u8>, String, String) {
    (
        level.is_none(),
        level,
        view.device.name.to_lowercase(),
        view.device.id.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(level: Level, battery: u8, minutes_left: Option<f64>) -> Alert {
        Alert {
            device_id: "AA".into(),
            device_name: "MX Master".into(),
            level,
            battery,
            coarse: None,
            minutes_left,
        }
    }

    #[test]
    fn low_alert_wording() {
        let a = alert(Level::Low, 18, Some(40.0));
        assert_eq!(a.notification_title(), "Battery low");
        assert_eq!(
            a.notification_body(),
            "MX Master: 18 % — battery is getting low."
        );
    }

    #[test]
    fn critical_alert_wording_with_estimate() {
        let a = alert(Level::Critical, 8, Some(12.2));
        assert_eq!(a.notification_title(), "Battery critical");
        assert_eq!(
            a.notification_body(),
            "MX Master: 8 % — plug it in now. It will switch off in about 12 min."
        );
        assert_eq!(a.card_title(), "Charge now: MX Master");
        assert_eq!(
            a.card_message(),
            "8 % left. It will switch off in about 12 min. Plug it in now."
        );
    }

    #[test]
    fn critical_alert_wording_without_estimate() {
        let a = alert(Level::Critical, 8, None);
        assert_eq!(a.notification_body(), "MX Master: 8 % — plug it in now.");
        assert_eq!(
            a.card_message(),
            "8 % left. It will switch off soon. Plug it in now."
        );
    }

    #[test]
    fn critical_alert_wording_under_a_minute() {
        let a = alert(Level::Critical, 1, Some(0.4));
        assert_eq!(
            a.card_message(),
            "1 % left. It will switch off in less than a minute. Plug it in now."
        );
    }

    #[test]
    fn coarse_alerts_leave_the_number_out() {
        let low = Alert {
            coarse: Some(Coarse::Low),
            ..alert(Level::Low, 20, None)
        };
        assert_eq!(low.notification_title(), "Battery low");
        assert_eq!(
            low.notification_body(),
            "MX Master: the battery is getting low."
        );

        let critical = Alert {
            coarse: Some(Coarse::Critical),
            ..alert(Level::Critical, 10, None)
        };
        assert_eq!(
            critical.notification_body(),
            "MX Master: the battery is almost empty — plug it in now."
        );
        assert_eq!(
            critical.card_message(),
            "The battery is almost empty. It will switch off soon. Plug it in now."
        );
    }

    #[test]
    fn alert_card_carries_the_wording() {
        let card = AlertCard::from(&alert(Level::Critical, 8, None));
        let json = serde_json::to_value(&card).unwrap();
        assert_eq!(json["deviceId"], "AA");
        assert_eq!(json["level"], "critical");
        assert_eq!(json["title"], "Charge now: MX Master");
        assert_eq!(
            json["message"],
            "8 % left. It will switch off soon. Plug it in now."
        );
    }

    #[test]
    fn device_view_derives_level_and_rounds_minutes() {
        let view = DeviceView::new(
            Device::new("a", "Mouse", Some(18), "test"),
            TH,
            Some(53.6),
            false,
        );
        assert_eq!(view.effective, Some(18));
        assert_eq!(view.level, Some(Level::Low));
        assert_eq!(view.minutes_left, Some(54.0));
        assert_eq!(view.depth, 0);

        let unknown = DeviceView::new(Device::new("b", "Speaker", None, "test"), TH, None, false);
        assert_eq!((unknown.effective, unknown.level), (None, None));
    }

    #[test]
    fn device_view_serializes_flat() {
        let device = Device::new("a", "Mouse", Some(18), "test")
            .usb()
            .kind(Kind::Mouse)
            .parent("r");
        let json = serde_json::to_value(DeviceView::new(device, TH, None, false)).unwrap();
        assert_eq!(json["id"], "a");
        assert_eq!(json["name"], "Mouse");
        assert_eq!(json["transport"], "usb");
        assert_eq!(json["kinds"], serde_json::json!(["mouse"]));
        assert_eq!(json["receiver"], false);
        assert_eq!(json["parent"], "r");
        assert!(json["coarse"].is_null());
        assert_eq!(json["effective"], 18);
        assert_eq!(json["level"], "low");
        assert!(json["charge"].is_null());
        assert_eq!(json["muted"], false);
        assert_eq!(json["depth"], 0);
    }

    #[test]
    fn a_low_level_needs_a_warning_unless_charging_or_muted() {
        let view = |battery| {
            DeviceView::new(
                Device::new("a", "Mouse", Some(battery), "test"),
                TH,
                None,
                false,
            )
        };
        assert!(view(18).needs_warning());
        assert!(view(8).needs_warning());
        assert!(!view(50).needs_warning());
        let charging = DeviceView::new(Device::new("a", "Mouse", Some(8), "test"), TH, None, true);
        assert!(!charging.needs_warning());
        let muted = DeviceView {
            muted: true,
            ..view(8)
        };
        assert!(!muted.needs_warning());
        let unknown = DeviceView::new(Device::new("b", "Speaker", None, "test"), TH, None, false);
        assert!(!unknown.needs_warning());
    }

    #[test]
    fn a_view_charges_as_the_device_says_or_else_as_the_monitor_infers() {
        let mouse = || Device::new("a", "Mouse", Some(18), "test");
        let view = |device: Device, inferred| DeviceView::new(device, TH, Some(40.0), inferred);

        let said = view(mouse().charge(Charge::Charging), false);
        assert_eq!(said.charge, Some(Charge::Charging));
        assert!(said.charging());
        // No time left while it charges; the level and its warning stay as they are.
        assert_eq!(said.minutes_left, None);
        assert_eq!(said.level, Some(Level::Low));

        assert_eq!(
            view(mouse().charge(Charge::Full), false).charge,
            Some(Charge::Full)
        );
        assert_eq!(view(mouse(), true).charge, Some(Charge::Charging));
        // What the device says wins over the guess.
        let not = view(mouse().charge(Charge::NotCharging), true);
        assert_eq!(not.charge, None);
        assert!(!not.charging());
        assert_eq!(not.minutes_left, Some(40.0));
        assert_eq!(view(mouse(), false).charge, None);
    }

    #[test]
    fn only_the_views_charge_reaches_the_frontend() {
        let device = Device::new("a", "Mouse", Some(18), "test").charge(Charge::NotCharging);
        let json = serde_json::to_value(DeviceView::new(device, TH, None, true)).unwrap();
        assert!(json["charge"].is_null());
        let device = Device::new("a", "Mouse", Some(18), "test").charge(Charge::Full);
        let json = serde_json::to_value(DeviceView::new(device, TH, None, false)).unwrap();
        assert_eq!(json["charge"], "full");
        let json = serde_json::to_value(DeviceView::new(
            Device::new("a", "Mouse", Some(18), "test"),
            TH,
            None,
            true,
        ))
        .unwrap();
        assert_eq!(json["charge"], "charging");
    }

    #[test]
    fn kinds_serialize_in_camel_case() {
        // ui/shared.js's KIND_LABELS uses these names.
        let all = [
            (Kind::Mouse, "mouse"),
            (Kind::PenTablet, "penTablet"),
            (Kind::NetworkAdapter, "networkAdapter"),
            (Kind::SecurityKey, "securityKey"),
            (Kind::CardReader, "cardReader"),
        ];
        for (kind, name) in all {
            assert_eq!(serde_json::to_value(kind).unwrap(), name);
        }
        assert_eq!(serde_json::to_value(Coarse::Normal).unwrap(), "normal");
        assert_eq!(
            serde_json::to_value(Transport::Bluetooth).unwrap(),
            "bluetooth"
        );
    }

    #[test]
    fn builders_set_the_new_fields() {
        let d = Device::new("r", "USB Receiver", None, "test")
            .usb()
            .receiver()
            .kinds([Kind::Keyboard, Kind::Mouse, Kind::Keyboard])
            .kind(Kind::Mouse);
        assert_eq!(d.transport, Transport::Usb);
        assert!(d.receiver);
        assert_eq!(d.kinds, [Kind::Mouse, Kind::Keyboard]);
        assert_eq!(d.parent, None);

        let plain = Device::new("a", "Mouse", None, "test");
        assert_eq!(plain.transport, Transport::Bluetooth);
        assert!(plain.kinds.is_empty() && !plain.receiver && plain.coarse.is_none());
    }

    #[test]
    fn coarse_levels_land_on_the_thresholds() {
        let th = Thresholds {
            low: 35,
            critical: 12,
        };
        assert_eq!(Coarse::Critical.percent(th), 12);
        assert_eq!(Coarse::Low.percent(th), 35);
        for word in [Coarse::Normal, Coarse::High, Coarse::Full] {
            assert_eq!(word.percent(th), 100);
        }
        assert_eq!(th.level(Coarse::Low.percent(th)), Level::Low);
        assert_eq!(th.level(Coarse::Critical.percent(th)), Level::Critical);
    }

    #[test]
    fn resolving_a_coarse_level_fills_the_battery() {
        let d = Device::new("k", "Keyboard", None, "test")
            .coarse(Coarse::Low)
            .resolve_coarse(TH);
        assert_eq!((d.battery, d.coarse), (Some(20), Some(Coarse::Low)));

        // A real percentage wins over the word.
        let both = Device::new("k", "Keyboard", Some(64), "test")
            .coarse(Coarse::Low)
            .resolve_coarse(TH);
        assert_eq!((both.battery, both.coarse), (Some(64), None));

        let neither = Device::new("s", "Speaker", None, "test").resolve_coarse(TH);
        assert_eq!((neither.battery, neither.coarse), (None, None));
    }

    fn view(id: &str, name: &str, battery: Option<u8>) -> DeviceView {
        DeviceView::new(Device::new(id, name, battery, "test"), TH, None, false)
    }

    fn usb_view(device: Device) -> DeviceView {
        DeviceView::new(device.usb(), TH, None, false)
    }

    fn order(views: &[DeviceView]) -> Vec<(&str, u8)> {
        views
            .iter()
            .map(|v| (v.device.id.as_str(), v.depth))
            .collect()
    }

    #[test]
    fn sorts_lowest_first_with_unknown_last() {
        let views = vec![
            view("1", "Speaker", None),
            view("2", "keyboard", Some(72)),
            view("3", "Mouse", Some(18)),
            view("4", "Alpha", Some(72)),
            view("5", "Amp", None),
        ];
        let ids: Vec<_> = sort_for_display(views)
            .into_iter()
            .map(|v| v.device.id)
            .collect();
        assert_eq!(ids, ["3", "4", "2", "5", "1"]);
    }

    #[test]
    fn usb_comes_before_bluetooth() {
        let views = vec![
            view("bt-low", "Earbuds", Some(5)),
            usb_view(Device::new("usb-none", "Webcam", None, "test")),
            usb_view(Device::new("usb-full", "Headset", Some(90), "test")),
        ];
        assert_eq!(
            order(&sort_for_display(views)),
            [("usb-full", 0), ("usb-none", 0), ("bt-low", 0)]
        );
    }

    #[test]
    fn equal_names_fall_back_to_the_id() {
        let views = vec![view("b", "Mouse", Some(50)), view("a", "mouse", Some(50))];
        assert_eq!(order(&sort_for_display(views)), [("a", 0), ("b", 0)]);
    }

    #[test]
    fn receivers_keep_their_devices_and_move_with_the_lowest() {
        let views = vec![
            usb_view(Device::new("kb", "USB Keyboard", Some(40), "test")),
            usb_view(Device::new("r", "USB Receiver", None, "test").receiver()),
            usb_view(Device::new("m", "Travel Mouse", Some(30), "test").parent("r")),
            usb_view(Device::new("k", "Wireless Keyboard", Some(12), "test").parent("r")),
            usb_view(Device::new("cam", "Webcam", None, "test")),
        ];
        // The receiver's group is placed by its lowest device (12), ahead of the
        // keyboard at 40; inside it, the lowest first.
        assert_eq!(
            order(&sort_for_display(views)),
            [("r", 0), ("k", 1), ("m", 1), ("kb", 0), ("cam", 0)]
        );
    }

    #[test]
    fn devices_behind_a_receiver_follow_it_into_its_section() {
        // A Bluetooth-flagged device behind a USB receiver is listed under it.
        let views = vec![
            view("bt", "Speaker", Some(50)),
            view("child", "Mouse", Some(60)).tap_parent("r"),
            usb_view(Device::new("r", "Receiver", None, "test").receiver()),
        ];
        assert_eq!(
            order(&sort_for_display(views)),
            [("r", 0), ("child", 1), ("bt", 0)]
        );
    }

    #[test]
    fn orphans_are_listed_on_their_own() {
        let views = vec![
            view("lost", "Mouse", Some(60)).tap_parent("gone"),
            view("a", "Alpha", Some(10)),
            view("deep", "Deep", Some(5)).tap_parent("lost"),
        ];
        // "lost" has a parent that isn't listed, so it is top-level; "deep" sits behind
        // a device that is itself behind a receiver, so it is top-level too.
        assert_eq!(
            order(&sort_for_display(views)),
            [("deep", 0), ("a", 0), ("lost", 0)]
        );
    }

    fn group_ids<'a>(groups: &[&'a [DeviceView]]) -> Vec<Vec<&'a str>> {
        groups
            .iter()
            .map(|g| g.iter().map(|v| v.device.id.as_str()).collect())
            .collect()
    }

    #[test]
    fn the_menu_order_ignores_the_sections_but_keeps_the_groups() {
        let views = sort_for_display(vec![
            usb_view(Device::new("r", "USB Receiver", None, "test").receiver()),
            usb_view(Device::new("m", "Travel Mouse", Some(30), "test").parent("r")),
            usb_view(Device::new("k", "Wireless Keyboard", Some(60), "test").parent("r")),
            usb_view(Device::new("cam", "Webcam", None, "test")),
            view("buds", "Earbuds", Some(12)),
            view("spk", "Speaker", None),
            view("pad", "Gamepad", Some(45)),
        ]);
        // Display order puts every USB device first; the menu orders the groups by
        // their lowest level across both sections, then the ones without a level.
        assert_eq!(
            group_ids(&groups_across_sections(&views)),
            [
                vec!["buds"],
                vec!["r", "m", "k"],
                vec!["pad"],
                vec!["spk"],
                vec!["cam"],
            ]
        );
        assert!(groups_across_sections(&[]).is_empty());
    }

    #[test]
    fn kinds_read_as_a_list_or_as_alternatives_for_a_receiver() {
        // Listed camera first whatever order a backend adds them in, as `HD Webcam
        // (webcam, microphone)` in PLAN §3.
        let webcam =
            Device::new("w", "Webcam", None, "test").kinds([Kind::Microphone, Kind::Webcam]);
        assert_eq!(webcam.kinds, [Kind::Webcam, Kind::Microphone]);
        assert_eq!(webcam.kinds_text(), "webcam, microphone");
        let receiver = Device::new("r", "Receiver", None, "test")
            .receiver()
            .kinds([Kind::Keyboard, Kind::Mouse]);
        assert_eq!(receiver.kinds_text(), "mouse or keyboard");
        assert_eq!(Device::new("x", "X", None, "test").kinds_text(), "");
    }

    #[test]
    fn kind_labels_match_the_page() {
        // ui/shared.js's KIND_LABELS, so the tray menu and the island use the same words.
        let js = include_str!("../../ui/shared.js");
        let start = js.find("export const KIND_LABELS").unwrap();
        let labels = &js[start..start + js[start..].find("});").unwrap()];
        let all = [
            Kind::Mouse,
            Kind::Keyboard,
            Kind::Keypad,
            Kind::Touchpad,
            Kind::PenTablet,
            Kind::Gamepad,
            Kind::Joystick,
            Kind::Remote,
            Kind::Headset,
            Kind::Headphones,
            Kind::Earbuds,
            Kind::Speaker,
            Kind::Microphone,
            Kind::Audio,
            Kind::Webcam,
            Kind::Camera,
            Kind::Storage,
            Kind::Printer,
            Kind::Scanner,
            Kind::Phone,
            Kind::Computer,
            Kind::Watch,
            Kind::NetworkAdapter,
            Kind::SecurityKey,
            Kind::CardReader,
            Kind::Serial,
            Kind::Display,
        ];
        for kind in all {
            let key = serde_json::to_value(kind).unwrap();
            let line = format!("  {}: '{}',", key.as_str().unwrap(), kind.label());
            assert!(labels.contains(&line), "{line}");
        }
        assert_eq!(labels.matches(": '").count(), all.len());
    }

    impl DeviceView {
        fn tap_parent(mut self, id: &str) -> Self {
            self.device.parent = Some(id.to_owned());
            self
        }
    }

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
            coarse: None,
            minutes_left: None,
        };
        let json = serde_json::to_value(&alert).unwrap();
        assert_eq!(json["deviceId"], "AA");
        assert_eq!(json["level"], "critical");
        assert!(json["minutesLeft"].is_null());
    }
}
