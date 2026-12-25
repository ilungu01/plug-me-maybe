//! What a device is, from what it declares (PLAN §4.1): pure tables shared by the
//! sources.
//!
//! USB: each interface's class, subclass and protocol, or the device's own when it has
//! no interfaces. A few kinds need the name too: an audio interface may belong to a
//! headset, headphones, a speaker or a microphone, and a still-image interface to a
//! camera or a phone.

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
        // HID boot devices. Other HID interfaces need their usages (phase 7).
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

    #[test]
    fn a_still_image_device_is_a_phone_when_its_name_says_so() {
        let ptp = [(0x06, 0x01, 0x01)];
        assert_eq!(kinds(&ptp, "iPhone"), [Kind::Phone]);
        assert_eq!(kinds(&ptp, "Igor's iPad"), [Kind::Phone]);
        assert_eq!(kinds(&ptp, "Canon EOS 90D"), [Kind::Camera]);
    }
}
