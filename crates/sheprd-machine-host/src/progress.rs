//! How far an install has got, shared by the installers and whoever drives
//! them. Plain values with no platform code, so a broker built anywhere can
//! hold them.

use std::sync::atomic::{AtomicBool, AtomicU64};

/// What a download reports while it runs, read by the UI thread.
#[derive(Debug, Default)]
pub struct Counter {
    pub done: AtomicU64,
    /// Zero until the server says.
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

/// Where a Linux install has got to, besides the bytes the counter holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Downloading,
    /// Checking the downloaded image's SHA-256 digest.
    Verifying,
    /// Converting the image and laying out the machine's files.
    Preparing,
}
