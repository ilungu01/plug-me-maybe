//! The hedgehog-case flow: the HyperX Pulsefire Haste 2 Core Wireless mouse over its
//! 2.4 GHz dongle.
//!
//! Over the dongle, Windows never learns this mouse's battery level: the level travels
//! in HyperX's own HID reports, which only HyperX NGENUITY reads. So this source asks
//! the dongle itself, with a protocol HyperX doesn't document. People reverse-engineered
//! it by recording NGENUITY's USB traffic:
//!
//! - The dongle (USB `03F0:0AB5`) has a vendor-defined HID collection (usage page
//!   `FF00`). Its reports are numbered, and the report ID is the command byte.
//! - **Link:** write `52 01`, zero-padded to the output report length. The reply
//!   `53 01 xx` has `xx != 0` while the mouse is on and linked.
//! - **Battery:** write `50 02`. The reply is `51 02 <level %> <charge status> …`, and
//!   bytes 6–7 carry the cell voltage in mV, low byte first. That layout was documented
//!   for the Haste 2 Wireless; the Core may leave the voltage at 0. The voltage is only
//!   logged, so a log can show how the mouse turns voltage into percent.
//! - Other reports in between (`FF` acks, `44`/`45`/`FB` after a reconnect) are skipped.
//! - For 2–5 s after power-on the mouse reports 40 % instead of its real level. A level
//!   is trusted only [`SETTLE`] after the link was first seen, and the caller is told
//!   when to read again.
//!
//! This is the one source that talks to a device instead of reading what the OS knows.
//! It only sends the two queries above and never writes settings.
//!
//! The protocol facts come from github.com/krisgfx9/Wireless-Device-Battery-Monitor
//! (`src/drivers/hyperx.cpp`) and github.com/PMarinov1994/ngenuity-linux-cli
//! (`docs/protocol`). Both are GPL-3.0; no code was taken from them.
//!
//! Everything here is pure and tested on every OS. The HID I/O lives in the
//! hedgehog-case source (`backends/usb/hedgehog.rs`), behind [`Transport`].

use std::time::{Duration, Instant};

use crate::model::{Device, Kind};

pub const SOURCE: &str = "hedgehog-case";

/// USB vendor ID: HP, which owns HyperX.
pub const VENDOR_ID: u16 = 0x03F0;
/// The Pulsefire Haste 2 Core Wireless 2.4 GHz dongle.
pub const PRODUCT_ID: u16 = 0x0AB5;
/// The first vendor-defined HID usage page.
pub const VENDOR_USAGE_PAGE: u16 = 0xFF00;

/// The device's stable id.
pub const DEVICE_ID: &str = "hedgehog-case:03F0:0AB5";
/// The name the mouse is shown with (the user chose it).
pub const NAME: &str = "ej-tvoiu-mati";
/// The mouse's parent: the dongle's row, once a USB source lists it (`usb:VVVV:PPPP`).
pub const DONGLE: &str = "usb:03F0:0AB5";

/// How long after the link comes up the level is ignored.
pub const SETTLE: Duration = Duration::from_secs(6);

pub const LINK_QUERY: [u8; 2] = [0x52, 0x01];
pub const BATTERY_QUERY: [u8; 2] = [0x50, 0x02];

/// How long to wait for the reply to one request.
const REPLY_TIMEOUT: Duration = Duration::from_millis(400);
/// A waking mouse may miss the first battery query.
const BATTERY_ATTEMPTS: usize = 3;
/// Unrelated reports read per attempt before giving up, so a chatty dongle can't keep
/// a read going.
const MAX_REPORTS: usize = 32;

/// One HID interface of the dongle, as the OS lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HidInterface {
    /// What the OS opens it by.
    pub path: String,
    pub usage_page: Option<u16>,
}

/// The interface that answers the queries: the vendor-defined collection.
pub fn pick(interfaces: &[HidInterface]) -> Option<&HidInterface> {
    interfaces
        .iter()
        .find(|i| i.usage_page.is_some_and(|page| page >= VENDOR_USAGE_PAGE))
}

/// A request as written: the query, zero-padded to the output report length (which
/// counts the report ID). `None` if the reports are too short for the query.
pub fn padded(query: &[u8], len: usize) -> Option<Vec<u8>> {
    (len >= query.len()).then(|| {
        let mut report = vec![0; len];
        report[..query.len()].copy_from_slice(query);
        report
    })
}

/// The bytes of a reply to `query` (report ID first), or `None` for another report.
/// A leading `00` (the OS's "unnumbered report" marker) is skipped.
fn reply(report: &[u8], query: [u8; 2]) -> Option<&[u8]> {
    let report = match report {
        [0, rest @ ..] => rest,
        _ => report,
    };
    (report.len() >= 3 && report[0] == query[0].wrapping_add(1) && report[1] == query[1])
        .then_some(report)
}

/// `53 01 xx`: whether the mouse is on and linked.
pub fn parse_link(report: &[u8]) -> Option<bool> {
    reply(report, LINK_QUERY).map(|r| r[2] != 0)
}

/// What a battery reply says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// In percent.
    pub level: u8,
    /// The cell voltage; `None` when the reply is too short for it or says 0.
    pub millivolts: Option<u16>,
}

/// `51 02 <level> <status> <°C> <°C> <mV low> <mV high>`: the level in percent and the
/// voltage. Above 100 isn't a level.
pub fn parse_battery(report: &[u8]) -> Option<Battery> {
    let r = reply(report, BATTERY_QUERY)?;
    (r[2] <= 100).then(|| Battery {
        level: r[2],
        millivolts: r
            .get(6..8)
            .map(|mv| u16::from_le_bytes([mv[0], mv[1]]))
            .filter(|&mv| mv != 0),
    })
}

/// The device as it is shown: a USB mouse, under the dongle's row when that is listed
/// and on its own in the USB section when it isn't.
pub fn device(battery: Option<u8>) -> Device {
    Device::new(DEVICE_ID, NAME, battery, SOURCE)
        .usb()
        .kind(Kind::Mouse)
        .parent(DONGLE)
}

/// The HID I/O the queries need: the hedgehog-case source implements it on the open
/// dongle; tests script it.
pub trait Transport {
    /// Writes one request (unpadded; the transport pads it to its report length).
    fn send(&mut self, query: &[u8]) -> Result<(), String>;
    /// The next input report, or `None` once `timeout` passes without one.
    fn receive(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, String>;
}

/// Sends `query` and returns the first reply `parse` accepts. `Ok(None)` when no reply
/// came in `attempts` tries.
fn query<T: Transport, R>(
    transport: &mut T,
    query: [u8; 2],
    parse: fn(&[u8]) -> Option<R>,
    attempts: usize,
) -> Result<Option<R>, String> {
    for _ in 0..attempts {
        transport.send(&query)?;
        let deadline = Instant::now() + REPLY_TIMEOUT;
        for _ in 0..MAX_REPORTS {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match transport.receive(left)? {
                Some(report) => {
                    if let Some(answer) = parse(&report) {
                        return Ok(Some(answer));
                    }
                }
                None => break,
            }
        }
    }
    Ok(None)
}

/// What one read of the dongle found.
#[derive(Debug, Clone, PartialEq)]
pub struct Poll {
    /// `None` when the dongle says the mouse is off (or in Bluetooth mode).
    pub device: Option<Device>,
    /// While the level settles: when to read again.
    pub read_again_at: Option<Instant>,
    /// The cell voltage the battery reply carried, for the log.
    pub millivolts: Option<u16>,
    /// Something to log: an I/O error or a reply that never came.
    pub problem: Option<String>,
}

/// The dongle's state between reads: since when its level can be trusted.
#[derive(Debug, Default)]
pub struct Dongle {
    /// Set when the link is first seen; cleared when the link goes away.
    trusted_from: Option<Instant>,
}

impl Dongle {
    /// The dongle isn't plugged in.
    pub fn absent(&mut self) {
        self.trusted_from = None;
    }

    /// The dongle is plugged in but can't be talked to: shown without a level.
    pub fn unreachable(&mut self) -> Device {
        self.trusted_from = None;
        device(None)
    }

    /// Asks the dongle whether the mouse is linked and, once its level has settled,
    /// for the level.
    ///
    /// A link reply that never comes counts as linked: the battery query decides. The
    /// first sighting of the link (also the first read after the app starts) starts the
    /// settle window, since the mouse may have just been switched on.
    pub fn poll<T: Transport>(&mut self, transport: &mut T, now: Instant) -> Poll {
        let mut problem = None;
        let linked = match query(transport, LINK_QUERY, parse_link, 1) {
            Ok(linked) => linked,
            Err(e) => {
                problem = Some(format!("link query failed: {e}"));
                None
            }
        };
        if linked == Some(false) {
            self.trusted_from = None;
            return Poll {
                device: None,
                read_again_at: None,
                millivolts: None,
                problem,
            };
        }

        let trusted_from = *self.trusted_from.get_or_insert(now + SETTLE);
        if now < trusted_from {
            return Poll {
                device: Some(device(None)),
                read_again_at: Some(trusted_from),
                millivolts: None,
                problem,
            };
        }

        let battery = match query(transport, BATTERY_QUERY, parse_battery, BATTERY_ATTEMPTS) {
            Ok(Some(battery)) => Some(battery),
            Ok(None) => {
                problem.get_or_insert_with(|| "no battery reply".to_owned());
                None
            }
            Err(e) => {
                problem.get_or_insert_with(|| format!("battery query failed: {e}"));
                None
            }
        };
        Poll {
            device: Some(device(battery.map(|b| b.level))),
            read_again_at: None,
            millivolts: battery.and_then(|b| b.millivolts),
            problem,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// Replies scripted per request: each `send` makes the next batch readable.
    #[derive(Default)]
    struct Script {
        replies: VecDeque<Vec<Vec<u8>>>,
        pending: VecDeque<Vec<u8>>,
        sent: Vec<Vec<u8>>,
        fail_send: bool,
    }

    impl Script {
        fn new(replies: &[&[&[u8]]]) -> Self {
            Self {
                replies: replies
                    .iter()
                    .map(|batch| batch.iter().map(|r| r.to_vec()).collect())
                    .collect(),
                ..Self::default()
            }
        }
    }

    impl Transport for Script {
        fn send(&mut self, query: &[u8]) -> Result<(), String> {
            if self.fail_send {
                return Err("device gone".into());
            }
            self.sent.push(query.to_vec());
            self.pending = self.replies.pop_front().unwrap_or_default().into();
            Ok(())
        }

        fn receive(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, String> {
            Ok(self.pending.pop_front())
        }
    }

    const LINKED: &[u8] = &[0x53, 0x01, 0x01, 0, 0, 0, 0, 0];
    const OFF: &[u8] = &[0x53, 0x01, 0x00, 0, 0, 0, 0, 0];
    const LEVEL_70: &[u8] = &[0x51, 0x02, 70, 0, 0, 0, 0, 0];
    /// 70 %, not charging, 25 °C, 0x051C mV.
    const LEVEL_70_1308_MV: &[u8] = &[0x51, 0x02, 70, 0, 0x19, 0, 0x1C, 0x05, 0, 0];
    const ACK: &[u8] = &[0xFF, 0x50, 0, 0];

    /// A dongle whose level has settled.
    fn settled(now: Instant) -> Dongle {
        Dongle {
            trusted_from: Some(now),
        }
    }

    #[test]
    fn the_mouse_is_a_usb_mouse_under_its_dongle() {
        let mouse = device(Some(70));
        // The id, name and source stay as they were, so its alert state carries over.
        assert_eq!(mouse.id, "hedgehog-case:03F0:0AB5");
        assert_eq!(mouse.name, "ej-tvoiu-mati");
        assert_eq!(mouse.source, "hedgehog-case");
        assert_eq!(mouse.battery, Some(70));
        assert_eq!(mouse.transport, crate::model::Transport::Usb);
        assert_eq!(mouse.kinds, [Kind::Mouse]);
        assert!(!mouse.receiver);
        assert_eq!(mouse.parent.as_deref(), Some(DONGLE));
        assert_eq!(DONGLE, format!("usb:{VENDOR_ID:04X}:{PRODUCT_ID:04X}"));
    }

    #[test]
    fn the_vendor_collection_is_picked() {
        let interfaces = [
            HidInterface {
                path: "mouse".into(),
                usage_page: Some(0x0001),
            },
            HidInterface {
                path: "unknown".into(),
                usage_page: None,
            },
            HidInterface {
                path: "vendor".into(),
                usage_page: Some(0xFF00),
            },
        ];
        assert_eq!(pick(&interfaces).map(|i| i.path.as_str()), Some("vendor"));
        assert_eq!(pick(&interfaces[..2]), None);
    }

    #[test]
    fn requests_are_padded_to_the_report_length() {
        assert_eq!(padded(&BATTERY_QUERY, 6).unwrap(), [0x50, 0x02, 0, 0, 0, 0]);
        assert_eq!(padded(&BATTERY_QUERY, 2).unwrap(), [0x50, 0x02]);
        assert_eq!(padded(&BATTERY_QUERY, 1), None);
        assert_eq!(padded(&BATTERY_QUERY, 0), None);
    }

    /// The level a reply parses to.
    fn level(report: &[u8]) -> Option<u8> {
        parse_battery(report).map(|b| b.level)
    }

    #[test]
    fn replies_are_parsed() {
        assert_eq!(parse_link(LINKED), Some(true));
        assert_eq!(parse_link(OFF), Some(false));
        assert_eq!(level(LEVEL_70), Some(70));
        assert_eq!(level(&[0x51, 0x02, 100]), Some(100));
        assert_eq!(level(&[0x51, 0x02, 0]), Some(0));
        // An unnumbered-report marker in front.
        assert_eq!(level(&[0x00, 0x51, 0x02, 33]), Some(33));
    }

    #[test]
    fn the_voltage_is_read_when_the_reply_has_it() {
        assert_eq!(
            parse_battery(LEVEL_70_1308_MV),
            Some(Battery {
                level: 70,
                millivolts: Some(1308)
            })
        );
        // Counted after an unnumbered-report marker too.
        assert_eq!(
            parse_battery(&[0x00, 0x51, 0x02, 70, 0, 0x19, 0, 0x1C, 0x05])
                .and_then(|b| b.millivolts),
            Some(1308)
        );
        // Left at 0, or cut off before it.
        assert_eq!(parse_battery(LEVEL_70).unwrap().millivolts, None);
        assert_eq!(
            parse_battery(&[0x51, 0x02, 70, 0, 0, 0, 0x1C])
                .unwrap()
                .millivolts,
            None
        );
    }

    #[test]
    fn other_reports_are_not_replies() {
        for report in [ACK, &[0x51, 0x03, 70], &[0x53, 0x01, 1], &[0x51, 0x02], &[]] {
            assert_eq!(parse_battery(report), None, "{report:02X?}");
        }
        assert_eq!(parse_battery(&[0x51, 0x02, 101]), None);
        assert_eq!(
            parse_battery(&[0x51, 0x02, 0xFF, 0, 0, 0, 0x1C, 0x05]),
            None
        );
        assert_eq!(parse_link(LEVEL_70), None);
    }

    #[test]
    fn a_settled_linked_mouse_reports_its_level() {
        let now = Instant::now();
        let mut script = Script::new(&[&[ACK, LINKED], &[ACK, &[0x44, 0x01], LEVEL_70_1308_MV]]);
        let poll = settled(now).poll(&mut script, now);
        assert_eq!(poll.device, Some(device(Some(70))));
        assert_eq!(poll.read_again_at, None);
        assert_eq!(poll.millivolts, Some(1308));
        assert_eq!(poll.problem, None);
        assert_eq!(script.sent, [LINK_QUERY.to_vec(), BATTERY_QUERY.to_vec()]);
        let shown = poll.device.unwrap();
        assert_eq!(
            (shown.id.as_str(), shown.name.as_str(), shown.source),
            ("hedgehog-case:03F0:0AB5", "ej-tvoiu-mati", "hedgehog-case")
        );
    }

    #[test]
    fn a_mouse_that_is_off_is_hidden_and_restarts_the_settle_window() {
        let now = Instant::now();
        let mut dongle = settled(now);
        let poll = dongle.poll(&mut Script::new(&[&[OFF]]), now);
        assert_eq!(poll.device, None);
        assert_eq!(poll.problem, None);

        // Switched on again: no level for the settle window, then a re-read.
        let later = now + Duration::from_secs(120);
        let mut script = Script::new(&[&[LINKED]]);
        let poll = dongle.poll(&mut script, later);
        assert_eq!(poll.device, Some(device(None)));
        assert_eq!(poll.read_again_at, Some(later + SETTLE));
        assert_eq!(script.sent, [LINK_QUERY.to_vec()], "no battery query yet");

        let mut script = Script::new(&[&[LINKED], &[LEVEL_70]]);
        let poll = dongle.poll(&mut script, later + SETTLE);
        assert_eq!(poll.device, Some(device(Some(70))));
        assert_eq!(poll.read_again_at, None);
    }

    #[test]
    fn the_first_read_waits_for_the_level_to_settle() {
        let now = Instant::now();
        let mut dongle = Dongle::default();
        let poll = dongle.poll(&mut Script::new(&[&[LINKED]]), now);
        assert_eq!(poll.device, Some(device(None)));
        assert_eq!(poll.read_again_at, Some(now + SETTLE));

        // A read in the window (e.g. Refresh now) keeps the original deadline.
        let poll = dongle.poll(&mut Script::new(&[&[LINKED]]), now + Duration::from_secs(2));
        assert_eq!(poll.read_again_at, Some(now + SETTLE));
    }

    #[test]
    fn unplugging_or_an_unreachable_dongle_restarts_the_settle_window() {
        let now = Instant::now();
        let mut dongle = settled(now);
        dongle.absent();
        let poll = dongle.poll(&mut Script::new(&[&[LINKED]]), now);
        assert_eq!(poll.read_again_at, Some(now + SETTLE));

        let mut dongle = settled(now);
        assert_eq!(dongle.unreachable(), device(None));
        let poll = dongle.poll(&mut Script::new(&[&[LINKED]]), now);
        assert_eq!(poll.read_again_at, Some(now + SETTLE));
    }

    #[test]
    fn a_missing_link_reply_counts_as_linked() {
        let now = Instant::now();
        let mut script = Script::new(&[&[ACK], &[LEVEL_70]]);
        let poll = settled(now).poll(&mut script, now);
        assert_eq!(poll.device, Some(device(Some(70))));
        assert_eq!(poll.problem, None);
    }

    #[test]
    fn the_battery_query_is_retried_while_the_mouse_wakes() {
        let now = Instant::now();
        let mut script = Script::new(&[&[LINKED], &[ACK], &[], &[LEVEL_70]]);
        let poll = settled(now).poll(&mut script, now);
        assert_eq!(poll.device, Some(device(Some(70))));
        assert_eq!(script.sent.len(), 4);
    }

    #[test]
    fn no_battery_reply_shows_the_mouse_without_a_level() {
        let now = Instant::now();
        let mut script = Script::new(&[&[LINKED]]);
        let poll = settled(now).poll(&mut script, now);
        assert_eq!(poll.device, Some(device(None)));
        assert_eq!(poll.millivolts, None);
        assert_eq!(poll.problem.as_deref(), Some("no battery reply"));
        assert_eq!(script.sent.len(), 1 + BATTERY_ATTEMPTS);
    }

    #[test]
    fn io_errors_show_the_mouse_without_a_level_and_are_reported() {
        let now = Instant::now();
        let mut script = Script {
            fail_send: true,
            ..Script::default()
        };
        let poll = settled(now).poll(&mut script, now);
        assert_eq!(poll.device, Some(device(None)));
        assert_eq!(
            poll.problem.as_deref(),
            Some("link query failed: device gone")
        );
    }

    #[test]
    fn a_chatty_dongle_cannot_keep_a_query_going() {
        let noise: Vec<&[u8]> = vec![ACK; MAX_REPORTS + 5];
        let mut script = Script::new(&[&noise]);
        assert_eq!(query(&mut script, LINK_QUERY, parse_link, 1), Ok(None));
        assert_eq!(script.pending.len(), 5);
    }
}
