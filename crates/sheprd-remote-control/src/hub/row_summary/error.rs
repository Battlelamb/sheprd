//! Why the agent gave no summary; shown on the chat's row as it says.

use sheprd_client::one_shot;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    // keep-sorted start
    #[error(transparent)]
    Agent(#[from] one_shot::Error),
    #[error("too many summaries are running; try again in a moment")]
    Busy,
    #[error("{agent} could not suggest a name in a separate session")]
    Naming {
        agent: &'static str,
        #[source]
        source: one_shot::Error,
    },
    // keep-sorted end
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
