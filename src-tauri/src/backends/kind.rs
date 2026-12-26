//! What a device is, from what it declares (PLAN §4.1, §4.2): pure tables shared by
//! the sources.
//!
//! - USB: each interface's class, subclass and protocol, or the device's own when it
//!   has no interfaces. A few kinds need the name too: an audio interface may belong to
//!   a headset, headphones, a speaker or a microphone, and a still-image interface to a
//!   camera or a phone.
//! - HID: the usages of the top-level collections, which say what a HID interface that
//!   isn't a boot keyboard or mouse is: a gamepad, a pen tablet, a security key…
//! - Bluetooth (PLAN §4.3), from the Bluetooth SIG's Assigned Numbers: a classic
//!   device's Class of Device and an LE device's GAP Appearance; BlueZ's icon name;
//!   the macOS device type (CoreBluetooth's `bt_type_*` keys); a few service UUIDs.

use crate::model::Kind;

/// A USB class triple: class, subclass, protocol.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct UsbClass {
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}

impl UsbClass {
    pub const fn new(class: u8, subclass: u8, protocol: u8) -> Self {
        Self {
            class,
            subclass,
            protocol,
        }
    }
}

/// A HID top-level collection's usage page and usage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct HidUsage {
    pub page: u16,
    pub usage: u16,
}

impl HidUsage {
    pub const fn new(page: u16, usage: u16) -> Self {
        Self { page, usage }
    }
}

/// The Telephony usage page: a headset's call buttons.
const TELEPHONY: u16 = 0x0B;
/// The FIDO Alliance usage page: a U2F/FIDO2 authenticator.
const FIDO: u16 = 0xF1D0;

/// The kinds a USB device declares through its interfaces and its HID usages together
/// (each kind once, in [`Kind`] order):
/// - a FIDO collection makes it a security key and nothing else: a YubiKey's keyboard
///   (it types one-time codes) and smart card are the key's own functions;
/// - the Telephony page turns plain audio into a headset: those are its call buttons.
///   Audio named a speaker, headphones or a microphone keeps that kind;
/// - a boot keyboard or mouse interface says what the device is: the keyboard
///   collection a gaming mouse adds for macros, or the mouse collection of a gaming
///   keyboard, doesn't count. A receiver keeps every kind it declares, since it may
///   carry any of them.
pub fn kinds_of_usb_device(
    interfaces: &[UsbClass],
    device: UsbClass,
    name: Option<&str>,
    usages: &[HidUsage],
    receiver: bool,
) -> Vec<Kind> {
    if usages.iter().any(|u| u.page == FIDO) {
        return vec![Kind::SecurityKey];
    }
    let mut kinds = kinds_from_usb_interfaces(interfaces, device, name);
    if usages.iter().any(|u| u.page == TELEPHONY)
        && let Some(audio) = kinds.iter_mut().find(|k| **k == Kind::Audio)
    {
        *audio = Kind::Headset;
    }
    let boot = interfaces
        .iter()
        .any(|i| i.class == 0x03 && i.subclass == 0x01 && matches!(i.protocol, 0x01 | 0x02));
    kinds.extend(kinds_from_hid_usages(usages).into_iter().filter(|kind| {
        receiver || !boot || !matches!(kind, Kind::Mouse | Kind::Keyboard | Kind::Keypad)
    }));
    kinds.sort_unstable();
    kinds.dedup();
    kinds
}

/// The kinds HID top-level usages declare (PLAN §4.2), each once, in [`Kind`] order.
/// System Control, Consumer Control and vendor pages never decide a kind, and Telephony
/// only refines audio ([`kinds_of_usb_device`]).
pub fn kinds_from_hid_usages(usages: &[HidUsage]) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = usages
        .iter()
        .filter_map(|u| match (u.page, u.usage) {
            (0x01, 0x02) => Some(Kind::Mouse),
            (0x01, 0x04) => Some(Kind::Joystick),
            (0x01, 0x05) => Some(Kind::Gamepad),
            (0x01, 0x06) => Some(Kind::Keyboard),
            (0x01, 0x07) => Some(Kind::Keypad),
            (0x0D, 0x02) => Some(Kind::PenTablet),
            (0x0D, 0x05) => Some(Kind::Touchpad),
            (FIDO, _) => Some(Kind::SecurityKey),
            _ => None,
        })
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    kinds
}

/// The kinds a USB device declares: those of its interfaces, or of its own class when
/// it lists none (Windows can't always read a device's interfaces). Every kind found,
/// in [`Kind`] order, without duplicates.
pub fn kinds_from_usb_interfaces(
    interfaces: &[UsbClass],
    device: UsbClass,
    name: Option<&str>,
) -> Vec<Kind> {
    let declared = if interfaces.is_empty() {
        std::slice::from_ref(&device)
    } else {
        interfaces
    };
    let words = words(name.unwrap_or_default());
    let has = |word: &str| words.iter().any(|w| w == word);
    let video = declared.iter().any(|c| c.class == 0x0E);

    let mut kinds: Vec<Kind> = declared
        .iter()
        .filter_map(|c| kind_of_interface(*c, video, &has))
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    kinds
}

/// One interface's kind, if the table has one. `video`: the device also has a video
/// interface, so its audio is a webcam's microphone.
fn kind_of_interface(c: UsbClass, video: bool, has: &dyn Fn(&str) -> bool) -> Option<Kind> {
    match (c.class, c.subclass, c.protocol) {
        // HID boot devices. Other HID interfaces need their usages (`kinds_of_usb_device`).
        (0x03, 0x01, 0x01) => Some(Kind::Keyboard),
        (0x03, 0x01, 0x02) => Some(Kind::Mouse),
        (0x01, _, _) => Some(audio_kind(video, has)),
        (0x0E, _, _) => Some(Kind::Webcam),
        (0x06, 0x01, 0x01) if has("iphone") || has("ipad") => Some(Kind::Phone),
        (0x06, 0x01, 0x01) => Some(Kind::Camera),
        (0x08, _, _) => Some(Kind::Storage),
        (0x07, _, _) => Some(Kind::Printer),
        (0x0B, _, _) => Some(Kind::CardReader),
        // CDC ACM: a serial port.
        (0x02, 0x02, _) => Some(Kind::Serial),
        // CDC ECM and NCM, and RNDIS in both of its forms.
        (0x02, 0x06 | 0x0D, _) | (0xE0, 0x01, 0x03) | (0xEF, 0x04, 0x01) => {
            Some(Kind::NetworkAdapter)
        }
        // Android Debug Bridge.
        (0xFF, 0x42, 0x01) => Some(Kind::Phone),
        // Xbox 360 and Xbox One controllers.
        (0xFF, 0x5D, 0x01) | (0xFF, 0x47, 0xD0) => Some(Kind::Gamepad),
        _ => None,
    }
}

/// An audio interface's kind: from the name when it says what the device is; a
/// webcam's audio is its microphone; otherwise plain audio.
fn audio_kind(video: bool, has: &dyn Fn(&str) -> bool) -> Kind {
    if has("headset") || has("headsets") {
        Kind::Headset
    } else if has("headphone") || has("headphones") {
        Kind::Headphones
    } else if has("speaker") || has("speakers") || has("soundbar") {
        Kind::Speaker
    } else if has("mic") || has("microphone") || has("microphones") || video {
        Kind::Microphone
    } else {
        Kind::Audio
    }
}

/// The name's words, in lower case: runs of letters and digits.
fn words(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The kinds a classic Bluetooth device's Class of Device declares: its major class,
/// then its minor class (bits 7–2), each kind once in [`Kind`] order. A combo
/// peripheral is a keyboard and a mouse.
pub fn kinds_from_cod(cod: u32) -> Vec<Kind> {
    let major = (cod >> 8) & 0x1F;
    let minor = (cod >> 2) & 0x3F;
    let mut kinds = Vec::new();
    match major {
        1 => kinds.push(Kind::Computer),
        2 => kinds.push(Kind::Phone),
        // Audio/video.
        4 => kinds.extend(match minor {
            1 | 2 => Some(Kind::Headset),
            4 => Some(Kind::Microphone),
            5 | 7 | 8 | 10 => Some(Kind::Speaker),
            6 => Some(Kind::Headphones),
            12 | 13 => Some(Kind::Camera),
            19 => Some(Kind::Audio),
            _ => None,
        }),
        // Peripheral: the upper two bits say keyboard or pointing device, the lower
        // four what else it is.
        5 => {
            match minor >> 4 {
                1 => kinds.push(Kind::Keyboard),
                2 => kinds.push(Kind::Mouse),
                3 => kinds.extend([Kind::Keyboard, Kind::Mouse]),
                _ => {}
            }
            kinds.extend(match minor & 0x0F {
                1 => Some(Kind::Joystick),
                2 => Some(Kind::Gamepad),
                3 => Some(Kind::Remote),
                5 | 7 => Some(Kind::PenTablet),
                6 => Some(Kind::CardReader),
                8 => Some(Kind::Scanner),
                _ => None,
            });
        }
        // Imaging: one flag per kind, in bits 4–7.
        6 => {
            let flags = [
                (4, Kind::Display),
                (5, Kind::Camera),
                (6, Kind::Scanner),
                (7, Kind::Printer),
            ];
            kinds.extend(
                flags
                    .into_iter()
                    .filter(|&(bit, _)| cod & (1 << bit) != 0)
                    .map(|(_, kind)| kind),
            );
        }
        // Wearable: a wristwatch.
        7 if minor == 1 => kinds.push(Kind::Watch),
        _ => {}
    }
    kinds.sort_unstable();
    kinds.dedup();
    kinds
}

/// The kind an LE device's GAP Appearance declares: category in bits 15–6,
/// subcategory in bits 5–0.
pub fn kind_from_appearance(appearance: u16) -> Option<Kind> {
    let category = (appearance >> 6) & 0x3FF;
    let subcategory = appearance & 0x3F;
    match (category, subcategory) {
        (0x001, _) => Some(Kind::Phone),
        (0x002, _) => Some(Kind::Computer),
        (0x003, _) => Some(Kind::Watch),
        (0x006, _) => Some(Kind::Remote),
        (0x00B, _) => Some(Kind::Scanner),
        // Human interface device.
        (0x00F, 1) => Some(Kind::Keyboard),
        (0x00F, 2) => Some(Kind::Mouse),
        (0x00F, 3) => Some(Kind::Joystick),
        (0x00F, 4) => Some(Kind::Gamepad),
        (0x00F, 5 | 7) => Some(Kind::PenTablet),
        (0x00F, 6) => Some(Kind::CardReader),
        (0x00F, 8) => Some(Kind::Scanner),
        (0x00F, 9) => Some(Kind::Touchpad),
        (0x00F, 10) => Some(Kind::Remote),
        (0x021, _) => Some(Kind::Speaker),
        (0x022, _) => Some(Kind::Microphone),
        // Wearable audio.
        (0x025, 1 | 5 | 6) => Some(Kind::Earbuds),
        (0x025, 2) => Some(Kind::Headset),
        (0x025, 3 | 4) => Some(Kind::Headphones),
        (0x029, _) => Some(Kind::Audio),
        _ => None,
    }
}

/// The kind of a BlueZ `Icon` name, which BlueZ derives from the class or appearance.
pub fn kind_from_label(icon: &str) -> Option<Kind> {
    match icon.trim() {
        "input-mouse" => Some(Kind::Mouse),
        "input-keyboard" => Some(Kind::Keyboard),
        "input-gaming" => Some(Kind::Gamepad),
        "input-tablet" => Some(Kind::PenTablet),
        "audio-headset" => Some(Kind::Headset),
        "audio-headphones" => Some(Kind::Headphones),
        // BlueZ's "other audio device".
        "audio-card" | "multimedia-player" => Some(Kind::Audio),
        "phone" => Some(Kind::Phone),
        "computer" => Some(Kind::Computer),
        "camera-video" | "camera-photo" => Some(Kind::Camera),
        "printer" => Some(Kind::Printer),
        "scanner" => Some(Kind::Scanner),
        "video-display" => Some(Kind::Display),
        "modem" | "network-wireless" => Some(Kind::NetworkAdapter),
        _ => None,
    }
}

/// The kind of a macOS Bluetooth device type, by CoreBluetooth's key for it
/// (`bt_type_keyboard`…). The types with no kind of their own (toys, sensors,
/// glasses…) have none.
pub fn kind_from_bt_type_key(key: &str) -> Option<Kind> {
    match key.strip_prefix("bt_type_")? {
        "keyboard" => Some(Kind::Keyboard),
        "mouse" => Some(Kind::Mouse),
        "apple_trackpad" => Some(Kind::Touchpad),
        "gamepad" | "toy_controller" => Some(Kind::Gamepad),
        "joystick" => Some(Kind::Joystick),
        "headset" | "handsfree" => Some(Kind::Headset),
        "headphones" => Some(Kind::Headphones),
        "speaker" | "portable_audio" | "car_stereo" | "hifi_stereo" | "a2dp" => Some(Kind::Speaker),
        "microphone" => Some(Kind::Microphone),
        "remote_control" => Some(Kind::Remote),
        "mobile_phone" | "cordless_phone" | "generic_phone" => Some(Kind::Phone),
        "desktop_computer" | "laptop_computer" | "generic_computer" => Some(Kind::Computer),
        "camera" | "video_camera" => Some(Kind::Camera),
        "display" | "video_display" => Some(Kind::Display),
        "printer" => Some(Kind::Printer),
        "scanner" => Some(Kind::Scanner),
        "watch" => Some(Kind::Watch),
        "card_reader" => Some(Kind::CardReader),
        "hearing_aid" => Some(Kind::Audio),
        _ => None,
    }
}

/// The kind a device's service UUIDs hint at, when nothing else says: the Headset and
/// Hands-Free profiles make a headset, an audio sink plain audio. HID services
/// (0x1124, 0x1812) say it is an input device, which has no kind of its own.
pub fn kind_from_uuids(uuids: &[u16]) -> Option<Kind> {
    const HEADSET: u16 = 0x1108;
    const HANDS_FREE: u16 = 0x111E;
    const AUDIO_SINK: u16 = 0x110B;
    if uuids.iter().any(|&u| u == HEADSET || u == HANDS_FREE) {
        Some(Kind::Headset)
    } else if uuids.contains(&AUDIO_SINK) {
        Some(Kind::Audio)
    } else {
        None
    }
}

/// The 16-bit value of a Bluetooth SIG UUID in its 128-bit form
/// (`0000xxxx-0000-1000-8000-00805f9b34fb`, case ignored).
pub fn uuid16(uuid: &str) -> Option<u16> {
    let uuid = uuid.trim().to_ascii_lowercase();
    let short = uuid
        .strip_prefix("0000")?
        .strip_suffix("-0000-1000-8000-00805f9b34fb")?;
    if short.len() != 4 {
        return None;
    }
    u16::from_str_radix(short, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: UsbClass = UsbClass::new(0, 0, 0);

    fn kinds(interfaces: &[Triple], name: &str) -> Vec<Kind> {
        let interfaces: Vec<UsbClass> = interfaces
            .iter()
            .map(|&(c, s, p)| UsbClass::new(c, s, p))
            .collect();
        kinds_from_usb_interfaces(&interfaces, NONE, Some(name))
    }

    type Triple = (u8, u8, u8);

    #[test]
    fn the_table_maps_each_interface() {
        let cases: &[(Triple, Option<Kind>)] = &[
            ((0x03, 0x01, 0x01), Some(Kind::Keyboard)),
            ((0x03, 0x01, 0x02), Some(Kind::Mouse)),
            ((0x03, 0x00, 0x00), None),
            ((0x03, 0x01, 0x00), None),
            ((0x01, 0x01, 0x00), Some(Kind::Audio)),
            ((0x0E, 0x01, 0x00), Some(Kind::Webcam)),
            ((0x06, 0x01, 0x01), Some(Kind::Camera)),
            ((0x08, 0x06, 0x50), Some(Kind::Storage)),
            ((0x07, 0x01, 0x02), Some(Kind::Printer)),
            ((0x0B, 0x00, 0x00), Some(Kind::CardReader)),
            ((0x02, 0x02, 0x01), Some(Kind::Serial)),
            ((0x02, 0x06, 0x00), Some(Kind::NetworkAdapter)),
            ((0x02, 0x0D, 0x00), Some(Kind::NetworkAdapter)),
            ((0xE0, 0x01, 0x03), Some(Kind::NetworkAdapter)),
            ((0xEF, 0x04, 0x01), Some(Kind::NetworkAdapter)),
            ((0xFF, 0x42, 0x01), Some(Kind::Phone)),
            ((0xFF, 0x47, 0xD0), Some(Kind::Gamepad)),
            ((0xFF, 0x5D, 0x01), Some(Kind::Gamepad)),
            ((0xFF, 0x00, 0x00), None),
            ((0x0A, 0x00, 0x00), None),
            // A Bluetooth radio has no kind (the USB source hides it anyway).
            ((0xE0, 0x01, 0x01), None),
        ];
        for &(interface, expected) in cases {
            assert_eq!(
                kinds(&[interface], "Device"),
                Vec::from_iter(expected),
                "{interface:02X?}"
            );
        }
    }

    #[test]
    fn a_composite_device_gets_every_kind_once_in_order() {
        // A gaming keyboard: boot keyboard, boot mouse (macro keys), vendor, HID.
        let keyboard = [
            (0x03, 0x01, 0x02),
            (0x03, 0x01, 0x01),
            (0xFF, 0x00, 0x00),
            (0x03, 0x00, 0x00),
            (0x03, 0x01, 0x01),
        ];
        assert_eq!(kinds(&keyboard, "K70"), [Kind::Mouse, Kind::Keyboard]);
    }

    #[test]
    fn the_device_class_counts_only_without_interfaces() {
        let printer = UsbClass::new(0x07, 0x01, 0x02);
        assert_eq!(
            kinds_from_usb_interfaces(&[], printer, None),
            [Kind::Printer]
        );
        let storage = [UsbClass::new(0x08, 0x06, 0x50)];
        assert_eq!(
            kinds_from_usb_interfaces(&storage, printer, None),
            [Kind::Storage]
        );
        assert!(kinds_from_usb_interfaces(&[], NONE, None).is_empty());
    }

    #[test]
    fn audio_takes_its_kind_from_the_name() {
        let audio = [(0x01, 0x01, 0x00), (0x01, 0x02, 0x00), (0x03, 0x00, 0x00)];
        assert_eq!(kinds(&audio, "Jabra EVOLVE 30 II Headset"), [Kind::Headset]);
        assert_eq!(kinds(&audio, "USB Headphones"), [Kind::Headphones]);
        assert_eq!(kinds(&audio, "Desk Speakers"), [Kind::Speaker]);
        assert_eq!(kinds(&audio, "Yeti Stereo Microphone"), [Kind::Microphone]);
        assert_eq!(kinds(&audio, "USB-C Mic"), [Kind::Microphone]);
        assert_eq!(kinds(&audio, "USB Audio Device"), [Kind::Audio]);
        // Whole words only.
        assert_eq!(kinds(&audio, "Speakerphone"), [Kind::Audio]);
        assert_eq!(kinds(&audio, "Micro DAC"), [Kind::Audio]);
    }

    #[test]
    fn a_webcams_audio_is_its_microphone() {
        // Video control and streaming, then audio control and streaming.
        let webcam = [
            (0x0E, 0x01, 0x00),
            (0x0E, 0x02, 0x00),
            (0x01, 0x01, 0x00),
            (0x01, 0x02, 0x00),
        ];
        assert_eq!(
            kinds(&webcam, "HD Webcam C615"),
            [Kind::Webcam, Kind::Microphone]
        );
    }

    fn usages(pairs: &[(u16, u16)]) -> Vec<HidUsage> {
        pairs.iter().map(|&(p, u)| HidUsage::new(p, u)).collect()
    }

    /// A Class of Device from its major and minor class (bits 12–8 and 7–2).
    fn cod(major: u32, minor: u32) -> u32 {
        (major << 8) | (minor << 2)
    }

    #[test]
    fn classes_of_device_map_to_kinds() {
        use Kind::*;
        let cases: &[(u32, &[Kind])] = &[
            (cod(1, 3), &[Computer]),
            (cod(2, 1), &[Phone]),
            (cod(4, 1), &[Headset]),
            (cod(4, 2), &[Headset]),
            (cod(4, 4), &[Microphone]),
            (cod(4, 5), &[Speaker]),
            (cod(4, 6), &[Headphones]),
            (cod(4, 7), &[Speaker]),
            (cod(4, 8), &[Speaker]),
            (cod(4, 10), &[Speaker]),
            (cod(4, 12), &[Camera]),
            (cod(4, 13), &[Camera]),
            (cod(4, 19), &[Audio]),
            (cod(4, 18), &[]),
            // Peripherals: the plan's Windows fixtures (major 5 + minor 0x20 / 0x10).
            (cod(5, 0x20), &[Mouse]),
            (cod(5, 0x10), &[Keyboard]),
            (cod(5, 0x30), &[Mouse, Keyboard]),
            (cod(5, 0x01), &[Joystick]),
            (cod(5, 0x02), &[Gamepad]),
            (cod(5, 0x03), &[Remote]),
            (cod(5, 0x05), &[PenTablet]),
            (cod(5, 0x07), &[PenTablet]),
            (cod(5, 0x06), &[CardReader]),
            (cod(5, 0x08), &[Scanner]),
            (cod(5, 0x22), &[Mouse, Gamepad]),
            (cod(5, 0x04), &[]),
            // Imaging: flags.
            (0x0610, &[Display]),
            (0x0620, &[Camera]),
            (0x0640, &[Scanner]),
            (0x0680, &[Printer]),
            (0x06C0, &[Printer, Scanner]),
            (cod(7, 1), &[Watch]),
            (cod(7, 2), &[]),
            (cod(0, 0), &[]),
            (cod(31, 0), &[]),
        ];
        for &(cod, kinds) in cases {
            assert_eq!(kinds_from_cod(cod), kinds, "{cod:#08X}");
        }
        // Service class bits (above bit 12) don't matter: a real headset's CoD.
        assert_eq!(kinds_from_cod(0x24_0404), [Headset]);
        // The plan's Windows fixture: major 4 + minor 0x01 → headset.
        assert_eq!(kinds_from_cod((4 << 8) | (0x01 << 2)), [Headset]);
    }

    /// An appearance from its category and subcategory.
    fn appearance(category: u16, subcategory: u16) -> u16 {
        (category << 6) | subcategory
    }

    #[test]
    fn appearances_map_to_kinds() {
        use Kind::*;
        let cases: &[(u16, Option<Kind>)] = &[
            (appearance(0x001, 0), Some(Phone)),
            (appearance(0x002, 3), Some(Computer)),
            (appearance(0x003, 1), Some(Watch)),
            (appearance(0x006, 0), Some(Remote)),
            (appearance(0x00B, 0), Some(Scanner)),
            (0x03C1, Some(Keyboard)),
            (0x03C2, Some(Mouse)),
            (0x03C3, Some(Joystick)),
            (0x03C4, Some(Gamepad)),
            (0x03C5, Some(PenTablet)),
            (0x03C7, Some(PenTablet)),
            (0x03C6, Some(CardReader)),
            (0x03C8, Some(Scanner)),
            (0x03C9, Some(Touchpad)),
            (0x03CA, Some(Remote)),
            (0x03C0, None),
            (appearance(0x021, 1), Some(Speaker)),
            (appearance(0x022, 1), Some(Microphone)),
            (appearance(0x025, 1), Some(Earbuds)),
            (appearance(0x025, 2), Some(Headset)),
            (appearance(0x025, 3), Some(Headphones)),
            (appearance(0x025, 4), Some(Headphones)),
            (appearance(0x025, 5), Some(Earbuds)),
            (appearance(0x025, 6), Some(Earbuds)),
            (appearance(0x025, 0), None),
            (appearance(0x029, 0), Some(Audio)),
            (appearance(0x02A, 1), None),
            (0, None),
        ];
        for &(value, kind) in cases {
            assert_eq!(kind_from_appearance(value), kind, "{value:#06X}");
        }
    }

    #[test]
    fn bluez_icons_map_to_kinds() {
        use Kind::*;
        let cases: &[(&str, Option<Kind>)] = &[
            ("input-mouse", Some(Mouse)),
            ("input-keyboard", Some(Keyboard)),
            ("input-gaming", Some(Gamepad)),
            ("input-tablet", Some(PenTablet)),
            ("audio-headset", Some(Headset)),
            ("audio-headphones", Some(Headphones)),
            ("audio-card", Some(Audio)),
            ("phone", Some(Phone)),
            ("computer", Some(Computer)),
            ("camera-video", Some(Camera)),
            ("camera-photo", Some(Camera)),
            ("printer", Some(Printer)),
            ("scanner", Some(Scanner)),
            ("video-display", Some(Display)),
            ("multimedia-player", Some(Audio)),
            ("modem", Some(NetworkAdapter)),
            ("network-wireless", Some(NetworkAdapter)),
            ("input-something-new", None),
            ("", None),
        ];
        for &(icon, kind) in cases {
            assert_eq!(kind_from_label(icon), kind, "{icon}");
        }
    }

    #[test]
    fn macos_device_types_map_to_kinds() {
        use Kind::*;
        let cases: &[(&str, Option<Kind>)] = &[
            ("bt_type_keyboard", Some(Keyboard)),
            ("bt_type_mouse", Some(Mouse)),
            ("bt_type_apple_trackpad", Some(Touchpad)),
            ("bt_type_gamepad", Some(Gamepad)),
            ("bt_type_joystick", Some(Joystick)),
            ("bt_type_toy_controller", Some(Gamepad)),
            ("bt_type_headset", Some(Headset)),
            ("bt_type_handsfree", Some(Headset)),
            ("bt_type_headphones", Some(Headphones)),
            ("bt_type_speaker", Some(Speaker)),
            ("bt_type_portable_audio", Some(Speaker)),
            ("bt_type_car_stereo", Some(Speaker)),
            ("bt_type_hifi_stereo", Some(Speaker)),
            ("bt_type_a2dp", Some(Speaker)),
            ("bt_type_microphone", Some(Microphone)),
            ("bt_type_remote_control", Some(Remote)),
            ("bt_type_mobile_phone", Some(Phone)),
            ("bt_type_cordless_phone", Some(Phone)),
            ("bt_type_desktop_computer", Some(Computer)),
            ("bt_type_laptop_computer", Some(Computer)),
            ("bt_type_camera", Some(Camera)),
            ("bt_type_video_camera", Some(Camera)),
            ("bt_type_display", Some(Display)),
            ("bt_type_video_display", Some(Display)),
            ("bt_type_printer", Some(Printer)),
            ("bt_type_scanner", Some(Scanner)),
            ("bt_type_watch", Some(Watch)),
            ("bt_type_card_reader", Some(CardReader)),
            ("bt_type_hearing_aid", Some(Audio)),
            ("bt_type_generic_toy", None),
            ("bt_type_glasses", None),
            ("bt_type_generic", None),
            ("keyboard", None),
            ("apple_magic_keyboard", None),
        ];
        for &(key, kind) in cases {
            assert_eq!(kind_from_bt_type_key(key), kind, "{key}");
        }
    }

    #[test]
    fn service_uuids_hint_at_audio() {
        assert_eq!(
            kind_from_uuids(&[0x110B, 0x110E, 0x111E]),
            Some(Kind::Headset)
        );
        assert_eq!(kind_from_uuids(&[0x1108]), Some(Kind::Headset));
        assert_eq!(kind_from_uuids(&[0x110B, 0x110C]), Some(Kind::Audio));
        assert_eq!(kind_from_uuids(&[0x1124, 0x1200]), None);
        assert_eq!(kind_from_uuids(&[0x1812, 0x180F]), None);
        assert_eq!(kind_from_uuids(&[]), None);
    }

    #[test]
    fn sig_uuids_shorten_to_16_bits() {
        assert_eq!(uuid16("0000110b-0000-1000-8000-00805f9b34fb"), Some(0x110B));
        assert_eq!(uuid16("00001812-0000-1000-8000-00805F9B34FB"), Some(0x1812));
        assert_eq!(
            uuid16(" 0000111E-0000-1000-8000-00805f9b34fb "),
            Some(0x111E)
        );
        // A vendor's own UUID, or a 32-bit SIG one.
        assert_eq!(uuid16("9ec813b4-256b-4090-93a8-a4f0e9107733"), None);
        assert_eq!(uuid16("0001110b-0000-1000-8000-00805f9b34fb"), None);
        assert_eq!(uuid16("0000zzzz-0000-1000-8000-00805f9b34fb"), None);
        assert_eq!(uuid16(""), None);
    }

    #[test]
    fn hid_usages_map_to_kinds() {
        let cases: &[((u16, u16), Option<Kind>)] = &[
            ((0x01, 0x02), Some(Kind::Mouse)),
            ((0x01, 0x04), Some(Kind::Joystick)),
            ((0x01, 0x05), Some(Kind::Gamepad)),
            ((0x01, 0x06), Some(Kind::Keyboard)),
            ((0x01, 0x07), Some(Kind::Keypad)),
            ((0x0D, 0x02), Some(Kind::PenTablet)),
            ((0x0D, 0x05), Some(Kind::Touchpad)),
            ((0xF1D0, 0x01), Some(Kind::SecurityKey)),
            // Never on their own: System Control, Consumer Control, vendor pages.
            ((0x01, 0x80), None),
            ((0x0C, 0x01), None),
            ((0xFF00, 0x01), None),
            ((0xFFC0, 0x0001), None),
            ((0x0B, 0x05), None),
            ((0x01, 0x01), None),
        ];
        for &(pair, expected) in cases {
            assert_eq!(
                kinds_from_hid_usages(&usages(&[pair])),
                Vec::from_iter(expected),
                "{pair:04X?}"
            );
        }
    }

    #[test]
    fn usages_add_to_the_interfaces_kinds() {
        // A gamepad: one HID interface that isn't a boot device.
        let hid = [UsbClass::new(0x03, 0x00, 0x00)];
        assert_eq!(
            kinds_of_usb_device(
                &hid,
                NONE,
                Some("Controller"),
                &usages(&[(0x01, 0x05)]),
                false
            ),
            [Kind::Gamepad]
        );
        // A mouse that isn't a boot mouse.
        assert_eq!(
            kinds_of_usb_device(&hid, NONE, None, &usages(&[(0x01, 0x02)]), false),
            [Kind::Mouse]
        );
        // A keyboard's media keys add nothing.
        let keyboard = [
            UsbClass::new(0x03, 0x01, 0x01),
            UsbClass::new(0x03, 0x00, 0x00),
        ];
        let media = usages(&[(0x01, 0x06), (0x0C, 0x01), (0x01, 0x80)]);
        assert_eq!(
            kinds_of_usb_device(&keyboard, NONE, None, &media, false),
            [Kind::Keyboard]
        );
        // A pen tablet that also offers a mouse mode, without boot interfaces.
        assert_eq!(
            kinds_of_usb_device(
                &hid,
                NONE,
                None,
                &usages(&[(0x0D, 0x02), (0x01, 0x02)]),
                false
            ),
            [Kind::Mouse, Kind::PenTablet]
        );
    }

    #[test]
    fn a_fido_collection_makes_a_security_key() {
        // A YubiKey: a boot keyboard (it types one-time codes), FIDO, a smart card.
        let key = [
            UsbClass::new(0x03, 0x01, 0x01),
            UsbClass::new(0x03, 0x00, 0x00),
            UsbClass::new(0x0B, 0x00, 0x00),
        ];
        let fido = usages(&[(0x01, 0x06), (0xF1D0, 0x01)]);
        assert_eq!(
            kinds_of_usb_device(&key, NONE, Some("YubiKey OTP+FIDO+CCID"), &fido, false),
            [Kind::SecurityKey]
        );
        // Without FIDO, a smart-card reader stays one.
        let reader = [UsbClass::new(0x0B, 0x00, 0x00)];
        assert_eq!(
            kinds_of_usb_device(&reader, NONE, None, &[], false),
            [Kind::CardReader]
        );
    }

    #[test]
    fn a_boot_interface_outweighs_macro_collections() {
        let boot_mouse = UsbClass::new(0x03, 0x01, 0x02);
        let boot_keyboard = UsbClass::new(0x03, 0x01, 0x01);
        let other = UsbClass::new(0x03, 0x00, 0x00);
        // A wired gaming mouse: a boot mouse and a keyboard collection for macros.
        let macros = usages(&[(0x01, 0x02), (0x01, 0x06), (0x0C, 0x01), (0xFF00, 0x01)]);
        assert_eq!(
            kinds_of_usb_device(&[boot_mouse, other], NONE, None, &macros, false),
            [Kind::Mouse]
        );
        // A gaming keyboard with a mouse collection and a keypad.
        let extras = usages(&[(0x01, 0x06), (0x01, 0x02), (0x01, 0x07)]);
        assert_eq!(
            kinds_of_usb_device(&[boot_keyboard, other], NONE, None, &extras, false),
            [Kind::Keyboard]
        );
        // Other kinds still count next to a boot interface.
        let pad = usages(&[(0x01, 0x05)]);
        assert_eq!(
            kinds_of_usb_device(&[boot_mouse, other], NONE, None, &pad, false),
            [Kind::Mouse, Kind::Gamepad]
        );
        // A receiver keeps every kind: a boot keyboard, and its mouse on another
        // interface.
        let mouse = usages(&[(0x01, 0x06), (0x01, 0x02)]);
        assert_eq!(
            kinds_of_usb_device(&[boot_keyboard, other], NONE, None, &mouse, true),
            [Kind::Mouse, Kind::Keyboard]
        );
    }

    #[test]
    fn telephony_makes_plain_audio_a_headset() {
        let audio = [
            UsbClass::new(0x01, 0x01, 0x00),
            UsbClass::new(0x01, 0x02, 0x00),
            UsbClass::new(0x03, 0x00, 0x00),
        ];
        let calls = usages(&[(0x0C, 0x01), (0x0B, 0x05)]);
        assert_eq!(
            kinds_of_usb_device(&audio, NONE, Some("Jabra Link 380"), &calls, false),
            [Kind::Headset]
        );
        // A name that says what it is wins.
        assert_eq!(
            kinds_of_usb_device(&audio, NONE, Some("Desk Speaker"), &calls, false),
            [Kind::Speaker]
        );
        // Without audio, Telephony says nothing.
        let hid = [UsbClass::new(0x03, 0x00, 0x00)];
        assert!(kinds_of_usb_device(&hid, NONE, None, &calls, false).is_empty());
        // Without Telephony, audio stays audio.
        let volume = usages(&[(0x0C, 0x01)]);
        assert_eq!(
            kinds_of_usb_device(&audio, NONE, Some("USB Audio"), &volume, false),
            [Kind::Audio]
        );
    }

    #[test]
    fn a_still_image_device_is_a_phone_when_its_name_says_so() {
        let ptp = [(0x06, 0x01, 0x01)];
        assert_eq!(kinds(&ptp, "iPhone"), [Kind::Phone]);
        assert_eq!(kinds(&ptp, "Igor's iPad"), [Kind::Phone]);
        assert_eq!(kinds(&ptp, "Canon EOS 90D"), [Kind::Camera]);
    }
}
