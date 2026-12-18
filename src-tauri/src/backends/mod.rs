//! Battery sources. Each backend reads what the OS already knows; none of them
//! connects to, pairs with or scans for devices. The one exception is the
//! hedgehog-case flow on Windows ([`hedgehog_case`]): the OS never learns the level of
//! a HyperX mouse on its dongle, so the Windows backend asks the plugged-in dongle with
//! two read-only queries.
//!
//! Every backend splits I/O from parsing: the parse functions are pure and tested
//! with fixtures on every OS.

pub mod demo;
pub mod hedgehog_case;
pub mod linux;
pub mod macos;
pub mod windows;

use std::sync::Arc;

use tokio::sync::mpsc;

use crate::model::Device;

/// Why a read happens, and the settings a backend may need for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadRequest {
    /// The user asked for it (*Refresh now*): a backend may do now the expensive
    /// work it otherwise rate-limits.
    pub user: bool,
    /// macOS: whether `system_profiler` may run (Settings).
    pub system_profiler: bool,
}

impl Default for ReadRequest {
    /// A routine read with the default settings.
    fn default() -> Self {
        Self {
            user: false,
            system_profiler: true,
        }
    }
}

pub trait Backend: Send + Sync + 'static {
    /// Read the current devices. Blocking implementations are fine; the service
    /// runs this on a blocking thread.
    fn read(&self, request: &ReadRequest) -> anyhow::Result<Vec<Device>>;

    /// Optional change notifications. Each message triggers a re-read; the default
    /// is `None` (poll only).
    fn subscribe(&self) -> Option<mpsc::Receiver<()>> {
        None
    }
}

/// The backend for the OS this build runs on.
pub fn platform() -> Arc<dyn Backend> {
    #[cfg(target_os = "linux")]
    return Arc::new(linux::BluezBackend::new());

    #[cfg(windows)]
    return Arc::new(windows::WindowsBackend::new());

    #[cfg(target_os = "macos")]
    return Arc::new(macos::MacBackend::new());

    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    Arc::new(Unsupported)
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

/// Placeholder for an OS without a backend.
#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
struct Unsupported;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
impl Backend for Unsupported {
    fn read(&self, _request: &ReadRequest) -> anyhow::Result<Vec<Device>> {
        anyhow::bail!("Reading battery levels isn't supported on this OS yet. Try --demo.")
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_mac;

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
}
