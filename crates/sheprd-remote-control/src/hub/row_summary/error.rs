//! Why the agent gave no summary; shown on the chat's row as it says.

use sheprd_client::one_shot;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    // keep-sorted start
    #[error(transparent)]
    Agent(#[from] one_shot::Error),
    #[error("too many summaries are running; try again in a moment")]
    Busy,
    #[error("{agent} {}", naming_reason(.source))]
    Naming {
        agent: &'static str,
        #[source]
        source: one_shot::Error,
    },
    // keep-sorted end
}

// The summary runner's own messages name Claude. Naming can use a different
// provider, and the phone should never see raw process or filesystem errors.
fn naming_reason(source: &one_shot::Error) -> &'static str {
    match source {
        one_shot::Error::Cancelled => "was stopped before it could suggest a name.",
        one_shot::Error::Empty => "returned no name. Try again after more conversation.",
        one_shot::Error::Failed => {
            "exited with an error. Check your sign-in on the computer and retry."
        }
        one_shot::Error::NoAgent => {
            "is unavailable for naming. Check that the CLI is installed and supports separate sessions."
        }
        one_shot::Error::Start(_) => "could not start. Check the CLI installation on the computer.",
        one_shot::Error::TimedOut => "took too long to suggest a name. Try again.",
    }
}

impl Error {
    /// How a request that ran an agent answers this failure.
    pub(crate) fn status(&self) -> axum::http::StatusCode {
        use axum::http::StatusCode;
        match self {
            Self::Busy => StatusCode::TOO_MANY_REQUESTS,
            Self::Agent(source) | Self::Naming { source, .. } => match source {
                one_shot::Error::NoAgent => StatusCode::CONFLICT,
                one_shot::Error::TimedOut => StatusCode::GATEWAY_TIMEOUT,
                one_shot::Error::Cancelled
                | one_shot::Error::Empty
                | one_shot::Error::Failed
                | one_shot::Error::Start(_) => StatusCode::BAD_GATEWAY,
            },
        }
    }
}
