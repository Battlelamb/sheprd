#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("Wait for a live frame before recording")]
    Unavailable,
    #[error("This stream is already recording or saving")]
    Busy,
    #[error("This viewer is not recording")]
    Inactive,
    #[error("No home directory for recordings")]
    NoHome,
    #[error("Could not save recording: {0}")]
    Io(#[from] std::io::Error),
    #[error("Could not encode video frame: {0}")]
    Encode(#[from] image::ImageError),
    #[error("Invalid recording frame")]
    Frame,
    #[error("Recording worker exited unexpectedly")]
    Worker,
}
