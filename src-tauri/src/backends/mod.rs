//! Device sources. Each one reads what the OS already knows; none of them connects
//! to, pairs with or scans for devices. The one exception is the hedgehog-case flow
//! on Windows ([`hedgehog_case`]): the OS never learns the level of a HyperX mouse on
//! its dongle, so the hedgehog-case source (`usb/hedgehog.rs`) asks the plugged-in
//! dongle with two read-only queries.
//!
//! Every OS has two sources: USB devices ([`usb`], the same code everywhere) and
//! Bluetooth devices (one backend per OS). [`kind`] has the tables that say what a
//! device is.
//!
//! [`Sources`] reads every source of the run in parallel and merges what they found
//! ([`merge`]). A source that fails reports a problem and keeps whatever devices it
//! still has; the other sources are unaffected (PLAN §3.2).
//!
//! Every backend splits I/O from parsing: the parse functions are pure and tested
//! with fixtures on every OS.

pub mod demo;
pub mod hedgehog_case;
#[cfg(target_os = "macos")]
mod iokit;
pub mod kind;
pub mod linux;
pub mod macos;
pub mod merge;
#[cfg(any(target_os = "linux", test))]
mod sysfs;
pub mod usb;
#[cfg(windows)]
mod win32;
pub mod windows;

use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use tokio::sync::mpsc;

use crate::model::Device;

/// Why a read happens, and the settings a backend may need for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadRequest {
    /// The user asked for it (*Refresh now*): a backend may do now the expensive
    /// work it otherwise rate-limits.
    pub user: bool,
    /// Whether built-in devices are listed too (Settings).
    pub show_built_in: bool,
}

impl Default for ReadRequest {
    /// A routine read with the default settings.
    fn default() -> Self {
        Self {
            user: false,
            show_built_in: false,
        }
    }
}

/// What one source found: its devices, and the problems it hit. A source that failed
/// completely has no devices and one problem; one that failed in part keeps the
/// devices it still has.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SourceRead {
    pub devices: Vec<Device>,
    pub problems: Vec<String>,
}

impl SourceRead {
    pub fn ok(devices: Vec<Device>) -> Self {
        Self {
            devices,
            problems: Vec::new(),
        }
    }

    pub fn failed(problem: impl Into<String>) -> Self {
        Self {
            devices: Vec::new(),
            problems: vec![problem.into()],
        }
    }
}

impl From<anyhow::Result<Vec<Device>>> for SourceRead {
    fn from(read: anyhow::Result<Vec<Device>>) -> Self {
        match read {
            Ok(devices) => Self::ok(devices),
            Err(e) => Self::failed(format!("{e:#}")),
        }
    }
}

pub trait Backend: Send + Sync + 'static {
    /// Read the current devices. Blocking is fine: [`Sources::read`] runs each source
    /// on its own thread. Never panic on what the OS returns: release builds abort on
    /// a panic, which would end the app.
    fn read(&self, request: &ReadRequest) -> SourceRead;

    /// Optional change notifications. Each message triggers a re-read; the default
    /// is `None` (poll only).
    fn subscribe(&self) -> Option<mpsc::Receiver<()>> {
        None
    }
}

/// What a source reads, which decides where its problems are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Usb,
    Bluetooth,
    Demo,
}

impl SourceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Usb => "usb",
            Self::Bluetooth => "bluetooth",
            Self::Demo => "demo",
        }
    }
}

/// Something that went wrong in one source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub source: SourceKind,
    pub message: String,
}

/// One read of every source, merged.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Reading {
    pub devices: Vec<Device>,
    pub problems: Vec<Problem>,
}

impl Reading {
    /// Nothing could be read: the same problem for every source.
    pub fn failed(sources: &Sources, message: &str) -> Self {
        Self {
            devices: Vec::new(),
            problems: sources
                .kinds()
                .map(|source| Problem {
                    source,
                    message: message.to_owned(),
                })
                .collect(),
        }
    }
}

/// The sources of this run.
pub struct Sources {
    list: Vec<(SourceKind, Arc<dyn Backend>)>,
}

impl Sources {
    pub fn new(list: Vec<(SourceKind, Arc<dyn Backend>)>) -> Self {
        Self { list }
    }

    /// `--demo`: the fake devices only.
    pub fn demo() -> Self {
        Self::new(vec![(SourceKind::Demo, Arc::new(demo::DemoBackend::new()))])
    }

    /// What the sources read, each kind once, in source order (two sources may read
    /// the same kind: on Windows, the hedgehog-case source is a USB source too).
    pub fn kinds(&self) -> impl Iterator<Item = SourceKind> + '_ {
        let mut seen = Vec::new();
        self.list.iter().map(|&(kind, _)| kind).filter(move |kind| {
            let first = !seen.contains(kind);
            if first {
                seen.push(*kind);
            }
            first
        })
    }

    /// Reads every source, each on its own thread, and merges the results. A reading
    /// takes as long as the slowest source. The service never reuses an earlier
    /// result (PLAN §3.2).
    pub fn read(&self, request: &ReadRequest) -> Reading {
        let reads = std::thread::scope(|scope| {
            let running: Vec<_> = self
                .list
                .iter()
                .map(|(kind, source)| {
                    let thread = std::thread::Builder::new()
                        .name(format!("read-{}", kind.name()))
                        .spawn_scoped(scope, move || source.read(request));
                    (*kind, source, thread)
                })
                .collect();
            running
                .into_iter()
                .map(|(kind, source, thread)| {
                    let read = match thread {
                        // Joined here, so a panic (debug builds only) stays in its
                        // source instead of ending the whole reading.
                        Ok(handle) => handle.join().unwrap_or_else(|_| {
                            SourceRead::failed("The device reader stopped unexpectedly.")
                        }),
                        // No thread to spare: read it on this one.
                        Err(_) => source.read(request),
                    };
                    (kind, read)
                })
                .collect::<Vec<_>>()
        });
        merge::merge(reads)
    }

    /// One channel fed by every source's change events. Capacity 1, so events that
    /// arrive while a read is pending coalesce into it. `None` when no source sends
    /// events.
    pub fn subscribe(&self) -> Option<mpsc::Receiver<()>> {
        let mut receivers: Vec<_> = self
            .list
            .iter()
            .filter_map(|(_, source)| source.subscribe())
            .collect();
        if receivers.len() <= 1 {
            return receivers.pop();
        }
        let (tx, rx) = mpsc::channel(1);
        for mut events in receivers {
            let tx = tx.clone();
            tauri::async_runtime::spawn(async move {
                while events.recv().await.is_some() {
                    if let Err(mpsc::error::TrySendError::Closed(())) = tx.try_send(()) {
                        return; // the service stopped
                    }
                }
            });
        }
        Some(rx)
    }
}

/// The sources for the OS this build runs on: USB devices, the Bluetooth backend, and
/// on Windows the hedgehog-case source, registered as USB too (PLAN §3.2).
pub fn platform() -> Sources {
    #[cfg(target_os = "linux")]
    let bluetooth: Arc<dyn Backend> = Arc::new(linux::BluezBackend::new());

    #[cfg(windows)]
    let bluetooth: Arc<dyn Backend> = Arc::new(windows::WindowsBackend::new());

    #[cfg(target_os = "macos")]
    let bluetooth: Arc<dyn Backend> = Arc::new(macos::MacBackend::new());

    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    let bluetooth: Arc<dyn Backend> = Arc::new(Unsupported);

    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    let usb: Arc<dyn Backend> = Arc::new(usb::list::UsbSource::start());

    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    let usb: Arc<dyn Backend> = Arc::new(Unsupported);

    // The HyperX mouse on its own, so a failing USB listing can't hide it. It shows
    // under its dongle, which the USB source lists.
    #[cfg(windows)]
    let hedgehog_case: Arc<dyn Backend> = Arc::new(usb::hedgehog::HedgehogCase::new());

    Sources::new(Vec::from([
        (SourceKind::Usb, usb),
        #[cfg(windows)]
        (SourceKind::Usb, hedgehog_case),
        (SourceKind::Bluetooth, bluetooth),
    ]))
}

/// `aa:bb:cc:dd:ee:ff`, `AA-BB-…` or `aabbccddeeff` → `AA:BB:CC:DD:EE:FF`, the form
/// every backend uses as the device id. `None` for anything else, including the
/// all-zero address.
pub fn normalize_mac(raw: &str) -> Option<String> {
    let digits: String = raw
        .trim()
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | '.'))
        .collect();
    if digits.len() != 12
        || !digits.bytes().all(|b| b.is_ascii_hexdigit())
        || digits.bytes().all(|b| b == b'0')
    {
        return None;
    }
    let upper = digits.to_ascii_uppercase();
    let pairs: Vec<&str> = (0..12).step_by(2).map(|i| &upper[i..i + 2]).collect();
    Some(pairs.join(":"))
}

/// Logs a failed best-effort read once per distinct message for the whole run, as
/// `<source>: <message>`: the device still shows with what was read (PLAN §3.2), and a
/// line per read would repeat at every interval. On Windows it goes to the shared
/// diagnostics log. Messages never name a path, a serial number or an address.
pub(crate) fn note_once(source: &str, message: &str) {
    static NOTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let line = format!("{source}: {message}");
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    if noted.contains(&line) {
        return;
    }
    #[cfg(windows)]
    win32::diag_line(&line);
    #[cfg(not(windows))]
    eprintln!("{line}");
    noted.push(line);
}

/// Placeholder for an OS without a backend.
#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
struct Unsupported;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
impl Backend for Unsupported {
    fn read(&self, _request: &ReadRequest) -> SourceRead {
        SourceRead::failed("Reading devices isn't supported on this OS yet. Try --demo.")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn addresses_are_normalized() {
        for raw in [
            "aa:bb:cc:dd:ee:0f",
            "AA-BB-CC-DD-EE-0F",
            " aabbccddee0f ",
            "aabb.ccdd.ee0f",
        ] {
            assert_eq!(
                normalize_mac(raw).as_deref(),
                Some("AA:BB:CC:DD:EE:0F"),
                "{raw}"
            );
        }
        for raw in [
            "aa:bb:cc:dd:ee",
            "gg:bb:cc:dd:ee:ff",
            "00:00:00:00:00:00",
            "",
            "Magic Mouse",
        ] {
            assert_eq!(normalize_mac(raw), None, "{raw}");
        }
    }

    /// A source that returns a fixed result after a delay, and may hand out a channel
    /// of change events.
    struct Fake {
        read: SourceRead,
        delay: Duration,
        events: Mutex<Option<mpsc::Receiver<()>>>,
    }

    impl Fake {
        fn new(read: SourceRead) -> Self {
            Self {
                read,
                delay: Duration::ZERO,
                events: Mutex::new(None),
            }
        }
    }

    impl Backend for Fake {
        fn read(&self, _request: &ReadRequest) -> SourceRead {
            std::thread::sleep(self.delay);
            self.read.clone()
        }

        fn subscribe(&self) -> Option<mpsc::Receiver<()>> {
            self.events.lock().unwrap().take()
        }
    }

    struct Panics;

    impl Backend for Panics {
        fn read(&self, _request: &ReadRequest) -> SourceRead {
            panic!("a broken source");
        }
    }

    fn mouse() -> Device {
        Device::new("AA:BB:CC:DD:EE:01", "Mouse", Some(40), "test")
    }

    fn webcam() -> Device {
        Device::new("usb:046D:0825@1-2", "Webcam", None, "test").usb()
    }

    #[test]
    fn a_failing_source_keeps_the_others() {
        let sources = Sources::new(vec![
            (
                SourceKind::Usb,
                Arc::new(Fake::new(SourceRead::ok(vec![webcam()]))),
            ),
            (
                SourceKind::Bluetooth,
                Arc::new(Fake::new(SourceRead::failed("Bluetooth is off"))),
            ),
        ]);
        let reading = sources.read(&ReadRequest::default());
        assert_eq!(reading.devices, [webcam()]);
        assert_eq!(
            reading.problems,
            [Problem {
                source: SourceKind::Bluetooth,
                message: "Bluetooth is off".into()
            }]
        );
    }

    #[test]
    fn a_partial_failure_keeps_its_devices() {
        let partial = SourceRead {
            devices: vec![mouse()],
            problems: vec!["Couldn't read the rest".into()],
        };
        let sources = Sources::new(vec![(SourceKind::Bluetooth, Arc::new(Fake::new(partial)))]);
        let reading = sources.read(&ReadRequest::default());
        assert_eq!(reading.devices, [mouse()]);
        assert_eq!(reading.problems.len(), 1);
    }

    #[test]
    fn a_panicking_source_becomes_a_problem() {
        let sources = Sources::new(vec![
            (SourceKind::Usb, Arc::new(Panics)),
            (
                SourceKind::Bluetooth,
                Arc::new(Fake::new(SourceRead::ok(vec![mouse()]))),
            ),
        ]);
        let reading = sources.read(&ReadRequest::default());
        assert_eq!(reading.devices, [mouse()]);
        assert_eq!(reading.problems[0].source, SourceKind::Usb);
    }

    #[test]
    fn sources_are_read_in_parallel() {
        let slow = |device: Device| {
            let mut fake = Fake::new(SourceRead::ok(vec![device]));
            fake.delay = Duration::from_millis(300);
            Arc::new(fake)
        };
        let sources = Sources::new(vec![
            (SourceKind::Usb, slow(webcam())),
            (SourceKind::Bluetooth, slow(mouse())),
        ]);
        let started = Instant::now();
        let reading = sources.read(&ReadRequest::default());
        // In sequence this would take 600 ms.
        assert!(
            started.elapsed() < Duration::from_millis(550),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(reading.devices, [webcam(), mouse()]);
    }

    #[test]
    fn a_failed_reading_names_every_source() {
        let sources = Sources::new(vec![
            (SourceKind::Usb, Arc::new(Fake::new(SourceRead::default()))),
            (
                SourceKind::Bluetooth,
                Arc::new(Fake::new(SourceRead::default())),
            ),
        ]);
        let reading = Reading::failed(&sources, "stopped");
        let kinds: Vec<_> = reading.problems.iter().map(|p| p.source).collect();
        assert_eq!(kinds, [SourceKind::Usb, SourceKind::Bluetooth]);
        assert!(reading.devices.is_empty());
    }

    #[test]
    fn each_kind_is_named_once() {
        let fake = || Arc::new(Fake::new(SourceRead::default()));
        let sources = Sources::new(vec![
            (SourceKind::Usb, fake()),
            (SourceKind::Usb, fake()),
            (SourceKind::Bluetooth, fake()),
        ]);
        let kinds: Vec<_> = sources.kinds().collect();
        assert_eq!(kinds, [SourceKind::Usb, SourceKind::Bluetooth]);
        // So a failed reading shows its message once per section.
        let reading = Reading::failed(&sources, "stopped");
        assert_eq!(reading.problems.len(), 2);
    }

    #[test]
    fn errors_become_problems() {
        let read: SourceRead = Err(anyhow::anyhow!("no adapter")).into();
        assert_eq!(read, SourceRead::failed("no adapter"));
        let read: SourceRead = Ok(vec![mouse()]).into();
        assert_eq!(read, SourceRead::ok(vec![mouse()]));
    }

    #[test]
    fn problems_serialize_with_their_source() {
        let problem = Problem {
            source: SourceKind::Bluetooth,
            message: "Bluetooth is off".into(),
        };
        assert_eq!(
            serde_json::to_value(problem).unwrap(),
            serde_json::json!({ "source": "bluetooth", "message": "Bluetooth is off" })
        );
    }

    #[test]
    fn events_from_every_source_reach_one_channel() {
        let with_events = || {
            let (tx, rx) = mpsc::channel(1);
            let fake = Fake::new(SourceRead::default());
            *fake.events.lock().unwrap() = Some(rx);
            (tx, Arc::new(fake))
        };
        let (usb_tx, usb) = with_events();
        let (bt_tx, bt) = with_events();
        let sources = Sources::new(vec![(SourceKind::Usb, usb), (SourceKind::Bluetooth, bt)]);
        let mut events = sources.subscribe().expect("two sources send events");

        tauri::async_runtime::block_on(async {
            usb_tx.send(()).await.unwrap();
            assert_eq!(events.recv().await, Some(()));
            bt_tx.send(()).await.unwrap();
            assert_eq!(events.recv().await, Some(()));
            // Once every source has stopped, so does the merged channel.
            drop((usb_tx, bt_tx));
            assert_eq!(events.recv().await, None);
        });
    }

    #[test]
    fn a_single_source_keeps_its_own_channel() {
        let (_tx, rx) = mpsc::channel(1);
        let fake = Fake::new(SourceRead::default());
        *fake.events.lock().unwrap() = Some(rx);
        let sources = Sources::new(vec![(SourceKind::Bluetooth, Arc::new(fake))]);
        assert!(sources.subscribe().is_some());

        let quiet = Sources::new(vec![(
            SourceKind::Demo,
            Arc::new(Fake::new(SourceRead::default())),
        )]);
        assert!(quiet.subscribe().is_none());
    }
}
