//! Battery sources. Each backend only reads what the OS already knows; none of
//! them connects to, pairs with or scans for devices.
//!
//! Every backend splits I/O from parsing: the parse functions are pure and tested
//! with fixtures on every OS.

pub mod demo;
pub mod linux;
pub mod windows;

use std::sync::Arc;

use tokio::sync::mpsc;

use crate::model::Device;

pub trait Backend: Send + Sync + 'static {
    /// Read the current devices. Blocking implementations are fine; the service
    /// runs this on a blocking thread.
    fn read(&self) -> anyhow::Result<Vec<Device>>;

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

    // Phase 8 adds the macOS backend here.
    #[cfg(not(any(target_os = "linux", windows)))]
    Arc::new(Unsupported)
}

/// Placeholder for an OS without a backend (yet).
#[cfg(not(any(target_os = "linux", windows)))]
struct Unsupported;

#[cfg(not(any(target_os = "linux", windows)))]
impl Backend for Unsupported {
    fn read(&self) -> anyhow::Result<Vec<Device>> {
        anyhow::bail!("Reading battery levels isn't supported on this OS yet. Try --demo.")
    }
}
