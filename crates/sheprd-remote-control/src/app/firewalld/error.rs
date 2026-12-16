use crate::app::firewall;
use std::{io, path::PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why firewalld's rules for the remote control port could not be changed.
/// The caller logs it and warns beside the remote control switch; remote
/// control itself carries on for loopback and open networks.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("{program} failed: {message}")]
    Failed {
        program: &'static str,
        message: String,
    },
    #[error("Could not {operation} {}", path.display())]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// A process this module started would not run, printed nothing to read,
    /// or did not finish. Defined once, in [`firewall`], which starts them;
    /// this module only says which port's rules it was carrying out.
    #[error(transparent)]
    Process(#[from] firewall::Error),
    /// A change failed and the best-effort undo of a rule it had raised
    /// failed too, so that rule may still stand in firewalld's
    /// configuration and open on a later reload. The failure that started
    /// it rides along typed as the source rather than being flattened into
    /// the message; `undo` names what the undo itself answered.
    #[error(
        "{cause}: a rule for {port}/tcp could not be removed ({undo}) and may still open on a reload"
    )]
    Stranded {
        port: u16,
        undo: String,
        #[source]
        cause: Box<dyn std::error::Error + Send + Sync + 'static>,
    },
    /// A permanent add gave up at the deadline while it may still have been
    /// landing: firewalld finishes a request even when the client that sent
    /// it is killed before the reply comes back, so the rule may stand in
    /// the zone it was raised in with nothing tracking it. The zone is
    /// recorded under no bind, so the plan raises the rule again and a
    /// later close takes it down however the add landed. The run's own
    /// error rides along typed as the source rather than being flattened
    /// into the message.
    #[error("{cause}: the run gave up while the rule for {port}/tcp may still have been landing")]
    Unknown {
        port: u16,
        zone: Option<String>,
        #[source]
        cause: Box<dyn std::error::Error + Send + Sync + 'static>,
    },
    // keep-sorted end
}
