//! Bounded SHFM frame headers, SHCF configuration, and viewer pacing.
//!
//! Validate the header before allocating a payload. JPEG geometry checks are
//! a preflight only. Bound the actual decoder too. The caller owns the
//! handshake, transport deadlines, and authorization for each viewer.

mod codec;
mod error;
pub use codec::*;
pub use error::Error as ScreenError;
pub use error::{Error, Result};
