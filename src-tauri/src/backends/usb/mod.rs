//! USB sources. On Windows, the hedgehog-case source (`hedgehog`) reads the HyperX
//! mouse through its dongle; it is registered as a USB source, so the mouse is listed
//! in the USB section.

// Compiled for tests on every OS too, so the settle timer's test runs everywhere.
#[cfg(any(windows, test))]
pub mod hedgehog;
