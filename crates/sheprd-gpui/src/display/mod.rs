//! Live display streaming for remote host desktops (macOS, Linux, Windows) and
//! ADB-connected Android devices (remote and local).
//!
//! Shares the `SHFM`/`SHCF` binary wire protocol, rate limiter, and JPEG
//! decompression-bomb checks from `sheprd_chat_protocol::screen`.

pub(crate) mod actions;
pub(crate) mod discovery;
pub(crate) mod live;
pub(crate) mod recording;
pub(crate) mod simulator;
pub(crate) mod stream;

#[cfg(test)]
mod tests;
