//! How a machine's setup guide opens. The guide itself is the app's; a
//! machine's files say whether it opens at once or quietly.

/// How a guide opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// At once: the user asked for it, or the machine was just installed.
    Shown,
    /// Out of sight until the agent answers: closed for good if the machine
    /// is set up already, shown if it is not or does not answer within the app's quiet wait.
    Quiet,
}
