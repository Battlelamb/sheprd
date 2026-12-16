//! Sheprd's side of remote control, without the server: the `[remote]`
//! table, the daemon as a user service, and the pairing dialog's state and
//! QR code. Nothing here needs Tokio or GPUI; the app runs the blocking
//! parts off its UI thread and draws the rest.

pub mod config;
pub mod edited;
pub mod enroll;
mod error;
pub mod favorites;
pub mod firewall;
pub mod firewalld;
pub mod labels;
pub mod pairing;
pub mod presence;
pub mod pull_requests;
pub mod push_status;
pub mod qr;
pub mod read;
pub mod recent_workspace;
pub mod relay_enroll;
pub mod relay_info;
pub mod relay_tokens;
pub mod service;
pub mod share;
pub mod shared_files;
pub mod shortcuts;
pub mod tags;
pub mod voice;

pub use error::{Error, Result};
