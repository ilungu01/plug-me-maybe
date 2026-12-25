//! HID report descriptors (PLAN §4.2): the usages of a descriptor's top-level
//! application collections, which say what a HID device is. Linux gives each HID
//! device's descriptor as a file (`report_descriptor`, readable by everyone); Windows
//! and macOS hand out the usages themselves.
//!
//! A generic item walker, enough for the top level:
//! - an item's prefix gives its size (`prefix & 3`: 0, 1, 2 or 4 data bytes), type and
//!   tag; `0xFE` starts a long item, skipped by its length;
//! - Usage Page is global state, saved and restored by Push and Pop;
//! - Usage is local: a 4-byte usage carries its own page in its high 16 bits, and a
//!   shorter one takes the page in force at the next main item, even a page declared
//!   after it. Local items end at every main item;
//! - the usages in force at a Collection (Application) at depth 0 are the device's.

use crate::backends::kind::HidUsage;

/// The usages of the descriptor's top-level application collections, each once, in
/// order. A truncated descriptor gives what came before the cut.
pub fn top_level_usages(descriptor: &[u8]) -> Vec<HidUsage> {
    // Item types and tags (HID 1.11 §6.2.2).
    const MAIN: u8 = 0;
    const GLOBAL: u8 = 1;
    const LOCAL: u8 = 2;
    const COLLECTION: u8 = 0xA;
    const END_COLLECTION: u8 = 0xC;
    const USAGE_PAGE: u8 = 0x0;
    const PUSH: u8 = 0xA;
    const POP: u8 = 0xB;
    const USAGE: u8 = 0x0;
    const APPLICATION: u32 = 0x01;

    let mut usages = Vec::new();
    let mut page: u16 = 0;
    let mut saved: Vec<u16> = Vec::new();
    // Usages since the last main item: (their own page, if 4 bytes long; usage).
    let mut local: Vec<(Option<u16>, u16)> = Vec::new();
    let mut depth = 0usize;
    let mut at = 0usize;
    while let Some(&prefix) = descriptor.get(at) {
        if prefix == 0xFE {
            // Long item: size, tag, then the data.
            let Some(&size) = descriptor.get(at + 1) else {
                break;
            };
            at += 3 + usize::from(size);
            continue;
        }
        let size = match prefix & 3 {
            3 => 4,
            n => usize::from(n),
        };
        let Some(data) = descriptor.get(at + 1..at + 1 + size) else {
            break; // truncated
        };
        let value = data
            .iter()
            .rev()
            .fold(0u32, |value, &byte| value << 8 | u32::from(byte));
        let (kind, tag) = ((prefix >> 2) & 3, prefix >> 4);
        match (kind, tag) {
            (GLOBAL, USAGE_PAGE) => page = value as u16,
            (GLOBAL, PUSH) => saved.push(page),
            (GLOBAL, POP) => page = saved.pop().unwrap_or(page),
            (LOCAL, USAGE) if size == 4 => {
                local.push((Some((value >> 16) as u16), value as u16));
            }
            (LOCAL, USAGE) => local.push((None, value as u16)),
            (MAIN, _) => {
                if tag == COLLECTION {
                    if depth == 0 && value == APPLICATION {
                        for &(own, usage) in &local {
                            let found = HidUsage::new(own.unwrap_or(page), usage);
                            if !usages.contains(&found) {
                                usages.push(found);
                            }
                        }
                    }
                    depth += 1;
                } else if tag == END_COLLECTION {
                    depth = depth.saturating_sub(1);
                }
                local.clear();
            }
            _ => {}
        }
        at += 1 + size;
    }
    usages
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(descriptor: &[u8]) -> Vec<(u16, u16)> {
        top_level_usages(descriptor)
            .into_iter()
            .map(|u| (u.page, u.usage))
            .collect()
    }

    /// The boot mouse of HID 1.11 Appendix E.10.
    const BOOT_MOUSE: &[u8] = &[
        0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x09, 0x01, 0xA1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29,
        0x03, 0x15, 0x00, 0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x05,
        0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95,
        0x02, 0x81, 0x06, 0xC0, 0xC0,
    ];

    /// The boot keyboard of HID 1.11 Appendix E.6.
    const BOOT_KEYBOARD: &[u8] = &[
        0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25,
        0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05,
        0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91,
        0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65, 0x05, 0x07, 0x19, 0x00, 0x29, 0x65,
        0x81, 0x00, 0xC0,
    ];

    /// A FIDO security key's descriptor (the layout CTAP specifies).
    const FIDO: &[u8] = &[
        0x06, 0xD0, 0xF1, 0x09, 0x01, 0xA1, 0x01, 0x09, 0x20, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75,
        0x08, 0x95, 0x40, 0x81, 0x02, 0x09, 0x21, 0x15, 0x00, 0x26, 0xFF, 0x00, 0x75, 0x08, 0x95,
        0x40, 0x91, 0x02, 0xC0,
    ];

    #[test]
    fn boot_devices_have_one_usage() {
        assert_eq!(pairs(BOOT_MOUSE), [(0x01, 0x02)]);
        assert_eq!(pairs(BOOT_KEYBOARD), [(0x01, 0x06)]);
        assert_eq!(pairs(FIDO), [(0xF1D0, 0x01)]);
    }

    #[test]
    fn every_top_level_collection_counts_in_order() {
        // A receiver's second interface: a mouse, then media keys, then system keys,
        // each under its report ID.
        let mut descriptor = Vec::new();
        for (page, usage) in [(0x01u8, 0x02u8), (0x0C, 0x01), (0x01, 0x80)] {
            descriptor.extend([0x05, page, 0x09, usage, 0xA1, 0x01, 0x85, 0x02]);
            descriptor.extend([0x09, 0x01, 0xA1, 0x00, 0x81, 0x02, 0xC0, 0xC0]);
        }
        assert_eq!(
            pairs(&descriptor),
            [(0x01, 0x02), (0x0C, 0x01), (0x01, 0x80)]
        );
        // The same collection twice counts once.
        let twice = [BOOT_MOUSE, BOOT_MOUSE].concat();
        assert_eq!(pairs(&twice), [(0x01, 0x02)]);
    }

    #[test]
    fn nested_application_collections_dont_count() {
        // Application (mouse) holding an application (keyboard) at depth 1.
        let descriptor = [
            0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x09, 0x06, 0xA1, 0x01, 0xC0, 0xC0,
        ];
        assert_eq!(pairs(&descriptor), [(0x01, 0x02)]);
        // A physical collection at the top doesn't count either.
        assert!(pairs(&[0x05, 0x01, 0x09, 0x02, 0xA1, 0x00, 0xC0]).is_empty());
    }

    #[test]
    fn short_usages_take_the_page_in_force_at_the_main_item() {
        // The page comes after the usage.
        assert_eq!(
            pairs(&[0x09, 0x05, 0x05, 0x01, 0xA1, 0x01, 0xC0]),
            [(0x01, 0x05)]
        );
        // Two-byte usage and page.
        assert_eq!(
            pairs(&[0x06, 0x00, 0xFF, 0x0A, 0x01, 0x02, 0xA1, 0x01, 0xC0]),
            [(0xFF00, 0x0201)]
        );
    }

    #[test]
    fn a_four_byte_usage_carries_its_own_page() {
        // Usage 0xF1D0_0001 while the page in force is Generic Desktop.
        assert_eq!(
            pairs(&[0x05, 0x01, 0x0B, 0x01, 0x00, 0xD0, 0xF1, 0xA1, 0x01, 0xC0]),
            [(0xF1D0, 0x01)]
        );
        // A four-byte usage page counts its low 16 bits.
        assert_eq!(
            pairs(&[0x07, 0x0C, 0x00, 0x00, 0x00, 0x09, 0x01, 0xA1, 0x01, 0xC0]),
            [(0x0C, 0x01)]
        );
    }

    #[test]
    fn push_and_pop_save_and_restore_the_page() {
        // Push with Generic Desktop, switch to Consumer, pop: Generic Desktop again.
        let descriptor = [
            0x05, 0x01, 0xA4, 0x05, 0x0C, 0xB4, 0x09, 0x02, 0xA1, 0x01, 0xC0,
        ];
        assert_eq!(pairs(&descriptor), [(0x01, 0x02)]);
        // A pop with nothing pushed keeps the page.
        assert_eq!(
            pairs(&[0x05, 0x0D, 0xB4, 0x09, 0x02, 0xA1, 0x01, 0xC0]),
            [(0x0D, 0x02)]
        );
    }

    #[test]
    fn local_items_end_at_every_main_item() {
        // A usage spent on an Input item doesn't reach the collection after it.
        let descriptor = [0x05, 0x01, 0x09, 0x06, 0x81, 0x02, 0xA1, 0x01, 0xC0];
        assert!(pairs(&descriptor).is_empty());
        // Nor does one spent on an End Collection.
        let descriptor = [
            0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0xC0, 0x09, 0x06, 0xC0, 0xA1, 0x01, 0xC0,
        ];
        assert_eq!(pairs(&descriptor), [(0x01, 0x02)]);
    }

    #[test]
    fn long_items_are_skipped_by_their_length() {
        let descriptor = [
            0xFE, 0x02, 0x10, 0x09, 0x06, 0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0xC0,
        ];
        // The long item's data (09 06) isn't read as a usage.
        assert_eq!(pairs(&descriptor), [(0x01, 0x06)]);
    }

    #[test]
    fn truncated_or_odd_descriptors_never_panic() {
        assert!(pairs(&[]).is_empty());
        assert!(pairs(&[0x05]).is_empty());
        assert!(pairs(&[0x05, 0x01, 0x09]).is_empty());
        assert!(pairs(&[0xFE]).is_empty());
        assert!(pairs(&[0xFE, 0xFF, 0x00, 0x01]).is_empty());
        // Cut after the first collection: what came before stays.
        assert_eq!(pairs(&BOOT_MOUSE[..8]), [(0x01, 0x02)]);
        // More End Collections than Collections.
        assert_eq!(
            pairs(&[0xC0, 0xC0, 0x05, 0x01, 0x09, 0x02, 0xA1, 0x01]),
            [(0x01, 0x02)]
        );
        // Every byte value as a prefix.
        let noise: Vec<u8> = (0..=255u8).collect();
        let _ = pairs(&noise);
    }
}
