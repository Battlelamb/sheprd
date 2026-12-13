pub(super) type Result<T> = std::result::Result<T, Error>;

#[derive(thiserror::Error, Debug)]
pub(super) enum Error {
    #[error("Both computers need a current pairing and authorized fleet access.")]
    Access,
    #[error("Send a first message on this computer before moving the chat again.")]
    FirstMessage,
    #[error("The destination could not activate the chat. Check its sign-in and try again.")]
    Agent,
    #[error("The destination has different commits. Resolve the branch on that computer first.")]
    Branch,
    #[error(
        "Finish the turn, approvals, background work and pending sends before moving this chat."
    )]
    Busy,
    #[error("Move canceled. The original chat stays here.")]
    Cancelled,
    #[error("The chat, files or destination changed. Review the move again.")]
    Changed,
    #[error(
        "Check the available disk space. Each checkout must fit within 2 GB and 100,000 files."
    )]
    Checkout,
    #[error(
        "Check the repository, branch and destination Git access. No credentials are forwarded."
    )]
    Git(#[source] sheprd_client::Error),
    #[error("Could not access the private move data.")]
    Io(#[from] std::io::Error),
    #[error("Invalid handoff data. Update both computers.")]
    Json(#[from] serde_json::Error),
    #[error(
        "This move exceeds the 50 MB transfer or safety limits. Push large commits or reduce the changes first."
    )]
    Limit,
    #[error("The destination did not answer. Check its fleet connection and Sheprd version.")]
    Offline,
    #[error(
        "Use a Git checkout with a known origin and a published base. Submodules, LFS and unsafe paths cannot move."
    )]
    Repository,
    #[error("{0}")]
    Refused(String),
    #[error(
        "Possible secret in the selected history or Git changes. Check them on the original computer."
    )]
    Sensitive,
    #[error("Only a private, saved, idle core chat can move. Update Sheprd and check sharing.")]
    Session,
    #[error("Could not verify the saved conversation.")]
    Thread(#[from] sheprd_chat_protocol::thread::Error),
    #[error("A handoff worker stopped.")]
    Worker(#[from] tokio::task::JoinError),
}
