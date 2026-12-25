//! What a device is, from what it declares (PLAN §4.1, §4.2): pure tables shared by
//! the sources.
//!
//! - USB: each interface's class, subclass and protocol, or the device's own when it
//!   has no interfaces. A few kinds need the name too: an audio interface may belong to
//!   a headset, headphones, a speaker or a microphone, and a still-image interface to a
//!   camera or a phone.
//! - HID: the usages of the top-level collections, which say what a HID interface that
//!   isn't a boot keyboard or mouse is: a gamepad, a pen tablet, a security key…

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
