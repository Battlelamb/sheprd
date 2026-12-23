//! Why a log refused a peer's checkpoint. [`Error`] names only the rule
//! that failed; these name the member or register as well, so the daemon's
//! log says what two lineages disagree on.

use super::{Error, MemberId};

/// Why [`super::Log::plan_checkpoint_adoption`] refused a checkpoint.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Refusal {
    // keep-sorted start
    #[error("it would roll access changes back from rev {held} to {offered}")]
    AccessBehind { held: u64, offered: u64 },
    #[error("it holds member {} at operation {offered}, this log at {held}", member.short())]
    Behind {
        member: MemberId,
        held: u64,
        offered: u64,
    },
    #[error("it lacks the flag that member {} signs in two places", .0.short())]
    Flag(MemberId),
    #[error("it lacks member {}", .0.short())]
    Missing(MemberId),
    #[error("it still lists member {}, which this log removed", .0.short())]
    Removed(MemberId),
    #[error(transparent)]
    Rule(#[from] Error),
    // keep-sorted end
}

impl Refusal {
    /// Whether it says the peer's log and this one went separate ways,
    /// rather than that the checkpoint is malformed, forged, or another
    /// fleet's.
    #[must_use]
    pub fn splits(&self) -> bool {
        match self {
            Self::Rule(error) => matches!(error, Error::Checkpoint | Error::Signer),
            _ => true,
        }
    }
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Rule(error) => error,
            _ => Self::Checkpoint,
        }
    }
}
