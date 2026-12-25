//! The hedgehog-case source: the HyperX mouse on its 2.4 GHz dongle, on Windows. The
//! protocol, and why the app talks to this one device at all, is in
//! [`hedgehog_case`](crate::backends::hedgehog_case); this is its HID I/O, its settle
//! timer and its wake channel.
//!
//! It is a source of its own, registered as USB (PLAN §3.2, §4.2):
//! - A failing Bluetooth read can't hide the mouse.
//! - Its own `subscribe()` wakes the service for the read that shows the level once
//!   it has settled.
//! - It never fails. A problem goes to the diagnostics log (`win32::diag_line`), and
//!   the mouse is shown without a level.
//!
//! Every read looks for the dongle's HID interfaces by USB ID, with one `DevGetObjects`
//! call. Without the dongle, that is all. With it, the read opens the dongle's vendor
//! collection, asks the mouse's level and closes it again.
//!
//! The settle timer is also compiled for tests on other OSes, so its test runs
//! everywhere. The rest is Windows-only.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

#[cfg(windows)]
pub use ffi::HedgehogCase;

/// Read this long after the level is due to settle, to be safely past it.
const SETTLE_MARGIN: Duration = Duration::from_millis(250);

/// Wakes the service for a read once the mouse's level has settled: one timer at a
/// time, each on its own thread.
struct SettleTimer {
    tx: mpsc::Sender<()>,
    /// Taken by [`subscribe`](Self::subscribe).
    rx: Mutex<Option<mpsc::Receiver<()>>>,
    /// A timer is running.
    pending: Arc<AtomicBool>,
}

impl SettleTimer {
    fn new() -> Self {
        let (tx, rx) = mpsc::channel(1);
        Self {
            tx,
            rx: Mutex::new(Some(rx)),
            pending: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The channel the wake-ups come on; `None` once it was taken.
    fn subscribe(&self) -> Option<mpsc::Receiver<()>> {
        self.rx.lock().ok()?.take()
    }

    /// Asks for a read at `at` (plus [`SETTLE_MARGIN`]). Ignored while a timer runs.
    fn wake_at(&self, at: Instant) {
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let tx = self.tx.clone();
        let pending = Arc::clone(&self.pending);
        let spawned = std::thread::Builder::new()
            .name("hedgehog-case-settle".into())
            .spawn(move || {
                std::thread::sleep(at.saturating_duration_since(Instant::now()) + SETTLE_MARGIN);
                pending.store(false, Ordering::Release);
                // Full means a read is already queued; that one will do.
                let _ = tx.try_send(());
            });
        if spawned.is_err() {
            // No timer: the level comes with the next interval read instead.
            self.pending.store(false, Ordering::Release);
        }
    }
}

#[cfg(windows)]
mod ffi {
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use tokio::sync::mpsc;
    use windows_sys::Win32::Devices::DeviceQuery::DevObjectTypeDeviceInterface;
    use windows_sys::Win32::Devices::HumanInterfaceDevice::{
        DEVPKEY_DeviceInterface_HID_ProductId, DEVPKEY_DeviceInterface_HID_UsagePage,
        DEVPKEY_DeviceInterface_HID_VendorId, GUID_DEVINTERFACE_HID, HIDP_CAPS,
        HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetPreparsedData, HidP_GetCaps,
        PHIDP_PREPARSED_DATA,
    };
    use windows_sys::Win32::Devices::Properties::{
        DEVPKEY_DeviceInterface_ClassGuid, DEVPKEY_DeviceInterface_Enabled, DEVPROP_BOOLEAN,
        DEVPROP_TRUE, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_GUID, DEVPROP_TYPE_UINT16,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, GENERIC_READ,
        GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::IO::{
        CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
    };
    use windows_sys::Win32::System::Threading::CreateEventW;

    use super::SettleTimer;
    use crate::backends::hedgehog_case::{self, HidInterface, Transport};
    use crate::backends::win32::{
        Objects, diag_line, equals, last_error, object_id, u16_prop, wide,
    };
    use crate::backends::{Backend, ReadRequest, SourceRead};
    use crate::model::Device;

    /// A write normally completes at once; this only guards against a hung device.
    const WRITE_TIMEOUT: Duration = Duration::from_millis(500);

    /// The hedgehog-case source: the HyperX dongle, looked for by USB ID on every read
    /// and opened only for the read.
    pub struct HedgehogCase {
        /// Held for a whole read, dongle I/O included. Only this source takes it; the
        /// diagnostics log has its own lock.
        state: Mutex<CaseState>,
        settle: SettleTimer,
    }

    #[derive(Default)]
    struct CaseState {
        dongle: hedgehog_case::Dongle,
        /// The last problem logged, so a lasting one is logged once.
        last_problem: Option<String>,
        /// Whether the dongle was plugged in at the last read; `None` before the first.
        present: Option<bool>,
        /// Log the report lengths at the first open after the dongle was found.
        describe_next_open: bool,
    }

    impl HedgehogCase {
        pub fn new() -> Self {
            Self {
                state: Mutex::default(),
                settle: SettleTimer::new(),
            }
        }

        /// The mouse, if the dongle is plugged in and doesn't say the mouse is off.
        /// Never fails the read: problems are logged and the mouse shows no level.
        fn read_mouse(&self) -> Option<Device> {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let interfaces = match dongle_interfaces() {
                Ok(interfaces) => interfaces,
                Err(e) => {
                    state.report(Some(format!("can't look for the dongle ({e})")));
                    state.dongle.absent();
                    return None;
                }
            };
            state.presence(&interfaces);
            if interfaces.is_empty() {
                state.report(None);
                state.dongle.absent();
                return None;
            }
            let opened = hedgehog_case::pick(&interfaces)
                .ok_or_else(|| "it has no vendor-defined HID collection".to_owned())
                .and_then(|interface| HidHandle::open(&interface.path));
            let mut hid = match opened {
                Ok(hid) => hid,
                Err(e) => {
                    state.report(Some(format!("found the dongle but can't open it ({e})")));
                    return Some(state.dongle.unreachable());
                }
            };
            if std::mem::take(&mut state.describe_next_open) {
                diag_line(&format!(
                    "opened it: output reports {} bytes, input reports {} bytes",
                    hid.output_len, hid.input_len
                ));
            }
            let poll = state.dongle.poll(&mut hid, Instant::now());
            // The reports go to the file only ahead of a new problem, to show what led to
            // it: the dongle sends so many that logging every read's would fill the file
            // in a day. The terminal gets them all.
            let explain = state.is_new_problem(&poll.problem);
            for line in hid.trace.drain(..) {
                if explain {
                    diag_line(&line);
                } else {
                    eprintln!("hedgehog-case: {line}");
                }
            }
            drop(hid);
            state.report(poll.problem.clone());
            let summary = match (&poll.device, poll.read_again_at) {
                (None, _) => "the mouse is off or in Bluetooth mode: hidden".to_owned(),
                (Some(_), Some(_)) => {
                    "the mouse is linked; its level is settling, reading again soon".to_owned()
                }
                (Some(device), None) => match (device.battery, poll.millivolts) {
                    (Some(level), Some(mv)) => format!("level {level} %, {mv} mV"),
                    (Some(level), None) => format!("level {level} %, no voltage in the reply"),
                    (None, _) => "no level".to_owned(),
                },
            };
            diag_line(&summary);
            if let Some(at) = poll.read_again_at {
                self.settle.wake_at(at);
            }
            poll.device
        }
    }

    impl Default for HedgehogCase {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Backend for HedgehogCase {
        fn read(&self, _request: &ReadRequest) -> SourceRead {
            SourceRead::ok(self.read_mouse().into_iter().collect())
        }

        /// The re-read once the mouse's level has settled.
        fn subscribe(&self) -> Option<mpsc::Receiver<()>> {
            self.settle.subscribe()
        }
    }

    impl CaseState {
        /// Logs when the dongle is plugged in or out (and its state at the first read).
        fn presence(&mut self, interfaces: &[HidInterface]) {
            let present = !interfaces.is_empty();
            if self.present == Some(present) {
                return;
            }
            self.present = Some(present);
            if !present {
                diag_line(&format!(
                    "no dongle with USB ID {:04X}:{:04X}",
                    hedgehog_case::VENDOR_ID,
                    hedgehog_case::PRODUCT_ID
                ));
                return;
            }
            self.describe_next_open = true;
            diag_line("dongle found");
            for interface in interfaces {
                let page = interface
                    .usage_page
                    .map_or_else(|| "unknown".to_owned(), |p| format!("{p:04X}"));
                diag_line(&format!("  usage page {page}: {}", interface.path));
            }
        }

        /// Whether [`report`](Self::report) would log `problem`: one that differs from
        /// the last.
        fn is_new_problem(&self, problem: &Option<String>) -> bool {
            problem.is_some() && *problem != self.last_problem
        }

        /// Logs a problem when it differs from the last one; `None` clears it.
        fn report(&mut self, problem: Option<String>) {
            if let Some(text) = &problem
                && self.is_new_problem(&problem)
            {
                diag_line(text);
            }
            self.last_problem = problem;
        }
    }

    /// The dongle's enabled HID interfaces (one per top-level collection), found by
    /// USB ID. Empty when it isn't plugged in. An interface's object ID is the path
    /// `CreateFileW` opens.
    fn dongle_interfaces() -> Result<Vec<HidInterface>, String> {
        let enabled: DEVPROP_BOOLEAN = DEVPROP_TRUE;
        let vendor: u16 = hedgehog_case::VENDOR_ID;
        let product: u16 = hedgehog_case::PRODUCT_ID;
        let filter = [
            equals(
                DEVPKEY_DeviceInterface_ClassGuid,
                DEVPROP_TYPE_GUID,
                &GUID_DEVINTERFACE_HID,
            ),
            equals(
                DEVPKEY_DeviceInterface_Enabled,
                DEVPROP_TYPE_BOOLEAN,
                &enabled,
            ),
            equals(
                DEVPKEY_DeviceInterface_HID_VendorId,
                DEVPROP_TYPE_UINT16,
                &vendor,
            ),
            equals(
                DEVPKEY_DeviceInterface_HID_ProductId,
                DEVPROP_TYPE_UINT16,
                &product,
            ),
        ];
        let objects = Objects::query(
            DevObjectTypeDeviceInterface,
            &[DEVPKEY_DeviceInterface_HID_UsagePage],
            &filter,
        )?;
        Ok(objects
            .iter()
            .map(|object| HidInterface {
                path: object_id(object),
                usage_page: u16_prop(object, &DEVPKEY_DeviceInterface_HID_UsagePage),
            })
            .filter(|interface| !interface.path.is_empty())
            .collect())
    }

    /// An open HID collection with overlapped I/O, closed on drop.
    struct HidHandle {
        handle: HANDLE,
        /// Signals the completion of each overlapped read or write.
        event: HANDLE,
        /// Report lengths from the collection's capabilities, report ID included.
        output_len: usize,
        input_len: usize,
        /// Every report sent and received, for the terminal (`cargo run`).
        trace: Vec<String>,
    }

    impl HidHandle {
        /// Opens a collection for reading and writing, shared with other apps (such as
        /// NGENUITY). No administrator rights are needed for a vendor collection.
        fn open(path: &str) -> Result<Self, String> {
            let path = wide(path);
            // SAFETY: `path` is NUL-terminated UTF-16; the other arguments are flags
            // or null.
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(last_error("CreateFileW"));
            }
            // From here `drop` closes whatever was opened.
            let mut hid = Self {
                handle,
                event: std::ptr::null_mut(),
                output_len: 0,
                input_len: 0,
                trace: Vec::new(),
            };

            let mut data: PHIDP_PREPARSED_DATA = 0;
            // SAFETY: `handle` is an open HID collection; `data` is an out-param.
            if !unsafe { HidD_GetPreparsedData(hid.handle, &mut data) } {
                return Err(last_error("HidD_GetPreparsedData"));
            }
            let mut caps = HIDP_CAPS::default();
            // SAFETY: `data` came from HidD_GetPreparsedData and is freed once, below.
            let status = unsafe { HidP_GetCaps(data, &mut caps) };
            // SAFETY: as above.
            unsafe { HidD_FreePreparsedData(data) };
            if status != HIDP_STATUS_SUCCESS {
                return Err(format!("HidP_GetCaps failed: 0x{:08X}", status as u32));
            }
            hid.output_len = caps.OutputReportByteLength.into();
            hid.input_len = caps.InputReportByteLength.into();
            if hid.input_len < 3 {
                return Err(format!("input reports too short ({} bytes)", hid.input_len));
            }

            // Manual reset, as overlapped I/O requires; each operation resets it.
            // SAFETY: no security attributes, no name.
            hid.event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if hid.event.is_null() {
                return Err(last_error("CreateEventW"));
            }
            Ok(hid)
        }

        /// One overlapped write (`write`) or read into `buffer`. `Ok(None)` on timeout,
        /// after the operation was cancelled.
        fn transfer(
            &mut self,
            write: bool,
            buffer: &mut [u8],
            timeout: Duration,
        ) -> Result<Option<usize>, String> {
            let what = if write { "WriteFile" } else { "ReadFile" };
            let mut overlapped = OVERLAPPED {
                hEvent: self.event,
                ..Default::default()
            };
            let len = buffer.len() as u32;
            // SAFETY: `buffer` and `overlapped` outlive the operation: every path
            // below waits for it to complete or be cancelled before returning.
            let started = unsafe {
                if write {
                    WriteFile(
                        self.handle,
                        buffer.as_ptr(),
                        len,
                        std::ptr::null_mut(),
                        &mut overlapped,
                    )
                } else {
                    ReadFile(
                        self.handle,
                        buffer.as_mut_ptr(),
                        len,
                        std::ptr::null_mut(),
                        &mut overlapped,
                    )
                }
            };
            // SAFETY: plain call.
            if started == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
                return Err(last_error(what));
            }

            let mut transferred = 0u32;
            let millis = u32::try_from(timeout.as_millis())
                .unwrap_or(u32::MAX)
                .max(1);
            // SAFETY: `overlapped` belongs to the operation started above.
            if unsafe {
                GetOverlappedResultEx(self.handle, &overlapped, &mut transferred, millis, 0)
            } != 0
            {
                return Ok(Some(transferred as usize));
            }
            // SAFETY: plain call.
            let wait_error = unsafe { GetLastError() };
            let timed_out = wait_error == WAIT_TIMEOUT || wait_error == ERROR_IO_INCOMPLETE;

            // Whatever went wrong, the operation must be over before `buffer` goes:
            // cancel it (a no-op if it already ended) and wait for it. It may have
            // completed in between; then its data counts.
            // SAFETY: as above; the final wait blocks until the operation is over.
            let finished = unsafe {
                CancelIoEx(self.handle, &overlapped);
                GetOverlappedResult(self.handle, &overlapped, &mut transferred, 1)
            };
            if finished != 0 {
                return Ok(Some(transferred as usize));
            }
            // SAFETY: plain call.
            let error = unsafe { GetLastError() };
            if timed_out && error == ERROR_OPERATION_ABORTED {
                return Ok(None);
            }
            Err(format!("{what} failed (error {error})"))
        }
    }

    impl Transport for HidHandle {
        fn send(&mut self, query: &[u8]) -> Result<(), String> {
            let mut report = hedgehog_case::padded(query, self.output_len)
                .ok_or_else(|| format!("output reports too short ({} bytes)", self.output_len))?;
            self.trace.push(format!("→ {}", hex(&report)));
            match self.transfer(true, &mut report, WRITE_TIMEOUT)? {
                Some(_) => Ok(()),
                None => Err("the write timed out".into()),
            }
        }

        fn receive(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, String> {
            let mut report = vec![0; self.input_len];
            let Some(len) = self.transfer(false, &mut report, timeout)? else {
                self.trace
                    .push(format!("← (nothing in {} ms)", timeout.as_millis()));
                return Ok(None);
            };
            report.truncate(len);
            self.trace.push(format!("← {}", hex(&report)));
            Ok(Some(report))
        }
    }

    impl Drop for HidHandle {
        fn drop(&mut self) {
            // SAFETY: each handle was opened by `open` and is closed exactly once. No
            // operation is in flight: `transfer` always waits for its own to finish.
            unsafe {
                if !self.event.is_null() {
                    CloseHandle(self.event);
                }
                CloseHandle(self.handle);
            }
        }
    }

    /// The first bytes of a report in hex: enough to recognize it in a trace.
    fn hex(report: &[u8]) -> String {
        let shown: Vec<String> = report.iter().take(12).map(|b| format!("{b:02X}")).collect();
        let more = if report.len() > 12 { " …" } else { "" };
        format!("{}{more} ({} bytes)", shown.join(" "), report.len())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::backends::hedgehog_case::{self, Dongle, LINK_QUERY, SETTLE, Transport};

    /// A dongle whose mouse is linked: it answers the link query, and nothing else.
    #[derive(Default)]
    struct Linked {
        replies: VecDeque<Vec<u8>>,
    }

    impl Transport for Linked {
        fn send(&mut self, query: &[u8]) -> Result<(), String> {
            if query == LINK_QUERY {
                self.replies.push_back(vec![0x53, 0x01, 0x01]);
            }
            Ok(())
        }

        fn receive(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, String> {
            Ok(self.replies.pop_front())
        }
    }

    /// When the next wake-up came, if one came within `limit`.
    fn next_wake_up(wakeups: &mut mpsc::Receiver<()>, limit: Duration) -> Option<Instant> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if wakeups.try_recv().is_ok() {
                return Some(Instant::now());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn the_settled_level_is_read_after_a_wake_up() {
        let timer = SettleTimer::new();
        let mut wakeups = timer.subscribe().expect("the channel");
        assert!(
            timer.subscribe().is_none(),
            "the channel is handed out once"
        );

        // The link came up almost SETTLE ago, so the test waits ~350 ms instead of ~6 s.
        let link_up = Instant::now()
            .checked_sub(SETTLE - Duration::from_millis(100))
            .expect("the clock has run for more than SETTLE");
        let poll = Dongle::default().poll(&mut Linked::default(), link_up);
        assert_eq!(
            poll.device,
            Some(hedgehog_case::device(None)),
            "no level yet"
        );
        let due = poll.read_again_at.expect("a read is asked for");
        assert_eq!(due - link_up, SETTLE);

        timer.wake_at(due);
        // One timer at a time: an earlier request while it runs is ignored.
        timer.wake_at(Instant::now());
        let woke = next_wake_up(&mut wakeups, Duration::from_secs(5)).expect("a wake-up");
        assert!(
            woke >= due + SETTLE_MARGIN,
            "woken before the level settled"
        );
        assert_eq!(
            next_wake_up(&mut wakeups, 2 * SETTLE_MARGIN),
            None,
            "woken twice"
        );

        // Once it has fired, the next settle gets a timer of its own.
        timer.wake_at(Instant::now());
        assert!(next_wake_up(&mut wakeups, Duration::from_secs(5)).is_some());
    }
}
