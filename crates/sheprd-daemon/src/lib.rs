//! Shared library core for `sheprd-acp`'s native session daemon.
#![doc = include_str!("../README.md")]

pub mod boot;
pub mod client;
mod error;
pub mod holder_protocol;
pub mod paths;
pub mod protocol;
pub mod scrollback;
pub mod store;

pub use error::{Error, Result};
pub use sheprd_session::spaces::Error as SpacesError;
