//! Blocking MCP client primitives shared by reviews and the host gateway.
mod credential;
mod destination;
pub mod http;
pub mod oauth;
pub use credential::{SavedCredential, Source};
use url::Url;
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid MCP endpoint")]
    InvalidApiUrl,
    #[error("sign in again")]
    Authentication,
    #[error("sign-in cancelled")]
    Cancelled,
    #[error("OAuth discovery or authorization failed")]
    OAuth(String),
    #[error("token rejected (HTTP {0})")]
    TokenRejected(u16),
    #[error("OAuth sign-in timed out")]
    OAuthTimeout,
    #[error("invalid JSON response")]
    Json(#[from] serde_json::Error),
    #[error("cannot read response")]
    Read(#[source] std::io::Error),
    #[error("response too large")]
    Size,
    #[error("HTTP {0}")]
    Status(u16),
    #[error("MCP request failed")]
    Transport(#[source] Box<ureq::Error>),
    #[error("invalid MCP response")]
    InvalidResponse,
}
impl From<ureq::Error> for Error {
    fn from(e: ureq::Error) -> Self {
        Self::Transport(Box::new(e))
    }
}
pub fn validate_api_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = Url::parse(trimmed).map_err(|_| Error::InvalidApiUrl)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::InvalidApiUrl);
    }
    let host = url.host_str().ok_or(Error::InvalidApiUrl)?;
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]");
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return Err(Error::InvalidApiUrl),
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}
