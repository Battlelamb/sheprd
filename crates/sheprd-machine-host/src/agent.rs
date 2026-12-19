//! Why talking to a machine's Sheprd Agent failed. The conversation itself
//! is the app's, which owns the connection.

mod error;

pub use error::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;
