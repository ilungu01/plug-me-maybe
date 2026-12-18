//! Battery sources. Each backend only reads what the OS already knows; none of
//! them connects to, pairs with or scans for devices.
//!
//! Every backend splits I/O from parsing: the parse functions are pure and tested
//! with fixtures on every OS.

pub mod demo;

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
    // Phases 6–8 add the Linux, Windows and macOS backends here.
    Arc::new(Unsupported)
}

/// Placeholder for an OS without a backend (yet).
struct Unsupported;

impl Backend for Unsupported {
    fn read(&self) -> anyhow::Result<Vec<Device>> {
        anyhow::bail!("Reading battery levels isn't supported on this OS yet. Try --demo.")
    }
}
