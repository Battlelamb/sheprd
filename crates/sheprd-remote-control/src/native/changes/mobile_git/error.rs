pub(super) type Result<T> = std::result::Result<T, Error>;

/// Keep subprocess output, local paths and credentials off the wire.
#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error(
        "Check the host GitHub account and repository access. No credentials are needed on the phone."
    )]
    Account(#[from] sheprd_github::Error),
    #[error("Open a listed Git worktree on a branch.")]
    Checkout,
    #[error("Finish the conflict or Git operation on the computer first.")]
    Conflict,
    #[error(
        "Git declined the operation. Check hooks, signing and the working tree on the computer."
    )]
    Declined,
    #[error("The remote or account could not be verified. Check GitHub access on the computer.")]
    Destination,
    #[error("Review the selected files, refs and message before continuing.")]
    Invalid,
    #[error("Could not access the checkout or operation record on the computer.")]
    Io(#[from] std::io::Error),
    #[error("The response could not be verified.")]
    Json(#[from] serde_json::Error),
    #[error("This checkout exceeds the safe phone limits. Inspect it on the computer.")]
    Limit,
    #[error("Git state, selected refs or acting account changed. Refresh and review again.")]
    Stale,
    #[error("Outcome unknown. Check the computer and remote history. Nothing was retried.")]
    Uncertain,
    #[error("Remote outcome unknown. Check the remote before continuing.")]
    Unconfirmed(#[source] sheprd_github::Error),
    #[error("Checkout unavailable or busy. Refresh the workspace and check its branch.")]
    Vcs(#[from] sheprd_vcs::Error),
}
