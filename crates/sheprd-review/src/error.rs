//! Typed errors returned by `sheprd-review`. Secret values never appear in
//! display messages or debug output.

use chrono::{DateTime, Utc};
use thiserror::Error;

/// Result alias using this crate's root [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("the review service rejected the credentials; sign in again")]
    Authentication,
    #[error("review service request cancelled")]
    Cancelled,
    #[error("the review service sign-in changed during the request; try again")]
    CredentialChanged,
    #[error("review service credential store: {0}")]
    Credentials(#[from] sheprd_credentials::Error),
    #[error("the review service denied access to this resource")]
    Forbidden,
    #[error(
        "the review service sign-in lacks a needed permission; sign in again in Settings > Providers"
    )]
    InsufficientScope,
    #[error("invalid review service API URL")]
    InvalidApiUrl,
    #[error("invalid review service API key or credential record")]
    InvalidCredential,
    #[error("invalid review service id {0:?}: use 1-32 lowercase letters, digits, or dashes")]
    InvalidServiceId(String),
    #[error("invalid pull request target: {0}")]
    InvalidTarget(String),
    #[error("this sign-in belongs to another server address; sign in again")]
    CredentialForOtherServer,
    #[error("review service MCP tool error ({code}): {message}")]
    Mcp { code: i64, message: String },
    #[error("review service {0:?} needs an API URL")]
    MissingApiUrl(String),
    #[error("no review service sign-in is configured")]
    NotSignedIn,
    #[error("review service OAuth flow failed: {0}")]
    OAuth(String),
    #[error("the token endpoint refused the sign-in (HTTP {0})")]
    TokenRejected(u16),
    #[error("review service OAuth sign-in timed out")]
    OAuthTimeout,
    #[error("review service response could not be parsed as JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("review service rate limit reached")]
    RateLimit { reset: Option<DateTime<Utc>> },
    #[error("failed to read review service response: {0}")]
    Read(#[source] std::io::Error),
    #[error("review service response exceeded the size limit")]
    Size,
    #[error("review service returned HTTP {0}")]
    Status(u16),
    #[error("select an organization for this review service in Settings > Providers")]
    TenantRequired,
    #[error("too many review services (at most {0})")]
    TooManyServices(usize),
    #[error("review service id {0:?} is used twice")]
    DuplicateServiceId(String),
    #[error("review service request failed: {0}")]
    Transport(Box<ureq::Error>),
    #[error("this review service does not offer {0}")]
    Unsupported(&'static str),
}

impl From<ureq::Error> for Error {
    fn from(error: ureq::Error) -> Self {
        Self::Transport(Box::new(error))
    }
}

impl From<sheprd_mcp::client::Error> for Error {
    fn from(e: sheprd_mcp::client::Error) -> Self {
        use sheprd_mcp::client::Error as Client;
        match e {
            Client::InvalidApiUrl => Self::InvalidApiUrl,
            Client::Authentication => Self::Authentication,
            Client::Cancelled => Self::Cancelled,
            Client::OAuth(v) => Self::OAuth(v),
            Client::TokenRejected(v) => Self::TokenRejected(v),
            Client::OAuthTimeout => Self::OAuthTimeout,
            Client::Json(v) => Self::Json(v),
            Client::Read(v) => Self::Read(v),
            Client::Size => Self::Size,
            Client::Status(v) => Self::Status(v),
            Client::Transport(v) => Self::Transport(v),
            Client::InvalidResponse => Self::Mcp {
                code: -32700,
                message: "invalid MCP reply".into(),
            },
        }
    }
}
