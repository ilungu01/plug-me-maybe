//! The USB source (PLAN §4.1): nusb's device list on every read, and its plug/unplug
//! watch, which asks for a re-read.
//!
//! - **Reads** list what the OS already knows; no device is opened. On Windows, nusb
//!   asks each device's hub for its interfaces (a standard descriptor request). Each
//!   OS adds whether a device is built in and its HID usages (`linux.rs`, `windows.rs`,
//!   `macos.rs`); Linux also the devices the kernel found behind a receiver, and the
//!   batteries it reads.
//! - **Plug/unplug events** come from nusb's watch, created before the first listing
//!   so no event is missed, and polled on a thread of its own: on Windows, polling it
//!   asks the new device's hub for its details. The first event of a burst asks for a
//!   re-read 500 ms later, so a hub and everything on it make one re-read; one more
//!   re-read follows 2 s after the burst's last event, for what an OS fills in late
//!   (Windows reads a new device's interfaces after it arrives). The interval poll
//!   still runs.

use std::collections::HashSet;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
use std::time::{Duration, Instant};

use futures_core::Stream;
use nusb::hotplug::HotplugWatch;
use nusb::{DeviceInfo, MaybeFuture};
use tokio::sync::mpsc;

#[cfg(target_os = "linux")]
use super::linux as os;
#[cfg(target_os = "macos")]
use super::macos as os;
#[cfg(windows)]
use super::windows as os;
use super::{UsbInfo, devices};
use crate::backends::kind::UsbClass;
use crate::backends::{Backend, ReadRequest, SourceRead};

/// How long after the first event of a burst the re-read comes.
const WINDOW: Duration = Duration::from_millis(500);
/// How long after the last event of a burst the follow-up re-read comes.
const FOLLOW_UP: Duration = Duration::from_secs(2);

pub struct UsbSource {
    events: Mutex<Option<mpsc::Receiver<()>>>,
}

impl UsbSource {
    /// Starts watching for plug/unplug events, if the OS allows it.
    pub fn start() -> Self {
        let events = match nusb::watch_devices() {
            Ok(watch) => spawn_watch(watch),
            Err(e) => {
                eprintln!("usb: no plug/unplug events ({e}); the list updates on the interval");
                None
            }
        };
        Self {
            events: Mutex::new(events),
        }
    }
}

impl Backend for UsbSource {
    fn read(&self, request: &ReadRequest) -> SourceRead {
        match list() {
            Ok(infos) => SourceRead::ok(devices(&infos, request.show_built_in)),
            Err(e) => SourceRead::failed(format!("Couldn't list USB devices ({e})")),
        }
    }

    fn subscribe(&self) -> Option<mpsc::Receiver<()>> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

/// Every USB device the OS knows, once each, with what its OS adds.
fn list() -> Result<Vec<UsbInfo>, nusb::Error> {
    let mut seen = HashSet::new();
    let listed: Vec<DeviceInfo> = nusb::list_devices()
        .wait()?
        .filter(|device| seen.insert(device.id()))
        .collect();
    let extras = os::Extras::new(&listed);
    Ok(listed
        .iter()
        .map(|device| {
            let mut info = info(device);
            extras.apply(device, &mut info);
            info
        })
        .collect())
}

/// Logs a failed extra once per distinct message for the whole run: the extras are
/// best effort, and the device still shows with what was read (PLAN §3.2). Messages
/// never name a path, a serial number or an address.
pub(super) fn note_once(message: &str) {
    static NOTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    if noted.iter().any(|seen| seen == message) {
        return;
    }
    noted.push(message.to_owned());
    #[cfg(windows)]
    crate::backends::win32::diag_line(&format!("usb: {message}"));
    #[cfg(not(windows))]
    eprintln!("usb: {message}");
}

/// What nusb says about a device. Only the product string it already has: asking the
/// device for strings would open it.
fn info(device: &DeviceInfo) -> UsbInfo {
    UsbInfo {
        vendor_id: device.vendor_id(),
        product_id: device.product_id(),
        class: UsbClass::new(device.class(), device.subclass(), device.protocol()),
        interfaces: device
            .interfaces()
            .map(|i| UsbClass::new(i.class(), i.subclass(), i.protocol()))
            .collect(),
        product: device.product_string().map(str::to_owned),
        bus_id: device.bus_id().to_owned(),
        port_chain: device.port_chain().to_vec(),
        fallback_location: format!("addr{}", device.device_address()),
        ..UsbInfo::default()
    }
}

/// Starts the thread that polls the watch; its channel asks for re-reads.
fn spawn_watch(watch: HotplugWatch) -> Option<mpsc::Receiver<()>> {
    let (tx, rx) = mpsc::channel(1);
    let spawned = std::thread::Builder::new()
        .name("usb-hotplug".into())
        .spawn(move || run_watch(watch, &tx));
    match spawned {
        Ok(_) => Some(rx),
        Err(e) => {
            eprintln!("usb: no plug/unplug events ({e}); the list updates on the interval");
            None
        }
    }
}

/// Wakes the watch thread when the watch has news.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Polls the watch, parked in between, until the service stops listening. The events
/// themselves don't matter: every re-read lists everything again.
fn run_watch(mut watch: HotplugWatch, tx: &mpsc::Sender<()>) {
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut bursts = Bursts::default();
    loop {
        loop {
            match Pin::new(&mut watch).poll_next(&mut cx) {
                Poll::Ready(Some(_)) => bursts.event(Instant::now()),
                Poll::Ready(None) => return,
                Poll::Pending => break,
            }
        }
        if bursts.due(Instant::now())
            && let Err(mpsc::error::TrySendError::Closed(())) = tx.try_send(())
        {
            return; // the service stopped
        }
        // An unpark between the poll and here makes this return at once.
        match bursts.next() {
            Some(at) => std::thread::park_timeout(at.saturating_duration_since(Instant::now())),
            None => std::thread::park(),
        }
    }
}

/// When plug/unplug events ask for a re-read: [`WINDOW`] after the first event of a
/// burst, and [`FOLLOW_UP`] after its last one.
#[derive(Debug, Default)]
struct Bursts {
    window: Option<Instant>,
    follow_up: Option<Instant>,
}

impl Bursts {
    fn event(&mut self, now: Instant) {
        self.window.get_or_insert(now + WINDOW);
        self.follow_up = Some(now + FOLLOW_UP);
    }

    /// Whether a re-read is due by `now`; each deadline counts once.
    fn due(&mut self, now: Instant) -> bool {
        let window = self.window.take_if(|at| *at <= now).is_some();
        let follow_up = self.follow_up.take_if(|at| *at <= now).is_some();
        window || follow_up
    }

    /// The next deadline, if any.
    fn next(&self) -> Option<Instant> {
        match (self.window, self.follow_up) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn one_event_asks_twice() {
        let t0 = Instant::now();
        let mut bursts = Bursts::default();
        assert_eq!(bursts.next(), None);
        bursts.event(t0);
        assert_eq!(bursts.next(), Some(t0 + WINDOW));
        assert!(!bursts.due(t0 + ms(499)));
        assert!(bursts.due(t0 + ms(500)));
        assert!(!bursts.due(t0 + ms(500)), "once");
        assert_eq!(bursts.next(), Some(t0 + FOLLOW_UP));
        assert!(!bursts.due(t0 + ms(1999)));
        assert!(bursts.due(t0 + FOLLOW_UP));
        assert_eq!(bursts.next(), None);
    }

    #[test]
    fn a_burst_asks_after_its_first_event_and_after_its_last() {
        let t0 = Instant::now();
        let mut bursts = Bursts::default();
        // A hub and three devices on it.
        for n in [0, 40, 120, 300] {
            bursts.event(t0 + ms(n));
        }
        // The first event set the window; later ones don't move it.
        assert_eq!(bursts.next(), Some(t0 + WINDOW));
        assert!(bursts.due(t0 + ms(500)));
        // The follow-up counts from the last event.
        assert_eq!(bursts.next(), Some(t0 + ms(300) + FOLLOW_UP));
        assert!(bursts.due(t0 + ms(2300)));
        assert!(!bursts.due(t0 + ms(5000)));
    }

    #[test]
    fn an_event_after_the_window_opens_a_new_one() {
        let t0 = Instant::now();
        let mut bursts = Bursts::default();
        bursts.event(t0);
        assert!(bursts.due(t0 + ms(500)));
        bursts.event(t0 + ms(1000));
        assert_eq!(bursts.next(), Some(t0 + ms(1500)));
        assert!(bursts.due(t0 + ms(1500)));
        assert_eq!(bursts.next(), Some(t0 + ms(3000)));
    }

    #[test]
    fn late_polling_catches_up_in_one_re_read() {
        let t0 = Instant::now();
        let mut bursts = Bursts::default();
        bursts.event(t0);
        // Both deadlines passed: one re-read, then nothing is left.
        assert!(bursts.due(t0 + ms(2500)));
        assert_eq!(bursts.next(), None);
        assert!(!bursts.due(t0 + ms(2500)));
    }

    #[test]
    #[ignore = "lists this machine's USB devices (read-only); run with --ignored"]
    fn the_source_lists_and_watches() {
        let source = UsbSource::start();
        assert!(source.subscribe().is_some(), "plug/unplug events");
        assert!(source.subscribe().is_none(), "handed out once");
        let read = source.read(&ReadRequest::default());
        assert!(read.problems.is_empty(), "{:?}", read.problems);
        for row in &read.devices {
            assert!(
                row.id.starts_with("usb:") && row.id.contains('@'),
                "{}",
                row.id
            );
            assert!(!row.name.trim().is_empty());
        }
    }

    #[test]
    fn the_waker_unparks_the_thread() {
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tx.send(std::thread::current()).unwrap();
            std::thread::park_timeout(Duration::from_secs(10));
        });
        let parked = rx.recv().unwrap();
        let started = Instant::now();
        Waker::from(Arc::new(Unpark(parked))).wake();
        thread.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
