use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Errors returned by binary stream framing and target validation.
#[derive(Debug, Error, Eq, PartialEq)]
pub enum Error {
    #[error("unexpected stream frame magic")]
    BadFrameMagic,
    #[error("unexpected stream config magic")]
    BadConfigMagic,
    #[error("stream frame exceeds size limit")]
    FrameTooLarge,
    #[error("heartbeat frame must not carry a payload")]
    HeartbeatPayload,
    #[error("invalid stream frame dimensions or length")]
    InvalidFrameHeader,
    #[error("invalid display target identifier")]
    InvalidTargetId,
    #[error("unsupported display target format")]
    InvalidTargetSpec,
}
