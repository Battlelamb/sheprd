//! Why the GitHub CLI's sign-in could not be read.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error(
        "GitHub CLI is signed in to a different account. Use `gh auth switch` to select the same account as Sheprd."
    )]
    AccountMismatch,
    #[error(
        "GitHub CLI on this device keeps its token in the macOS keychain, which SSH sessions cannot read. Sign in here instead, or run `gh auth login --insecure-storage` there."
    )]
    HostKeychain,
    #[error(
        "GitHub CLI (gh) was not found on this device. Install it there and run `gh auth login`, or sign in here."
    )]
    HostMissing,
    #[error(
        "This device's GitHub CLI did not answer within 20 seconds. Check that the device is reachable and `gh auth status` there, then try again."
    )]
    HostTimeout,
    #[error("GitHub CLI (gh) was not found. Install it and run `gh auth login`, or sign in here.")]
    Missing,
    #[error("Could not run the GitHub CLI (gh).")]
    Process(#[source] Box<crate::Error>),
    #[error(
        "GitHub rejected the GitHub CLI's token. Run `gh auth login` to renew it, then try again."
    )]
    Rejected,
    #[error("GitHub CLI is not signed in to github.com. Run `gh auth login`, then try again.")]
    SignedOut,
    #[error("GitHub CLI did not answer within 10 seconds. Check `gh auth status`, then try again.")]
    Timeout,
    // keep-sorted end
}
