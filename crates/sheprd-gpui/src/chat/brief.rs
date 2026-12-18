//! The brief a new chat starts with (`sheprd chat new --prompt`): another
//! agent's task, which `sheprd-acp` sends as the chat's first prompt and
//! marks as that agent's, so clients show it as a brief to read.
//!
//! The text rides in a private file `sheprd-acp` reads and then deletes,
//! named by `--brief-file`. A Herdr tab's typed line names it through
//! [`FILE_ENV`] in the tab's environment, so the line does not depend on
//! where the file is, as for the program's own path. A chat on another host
//! reads a copy of the file there ([`stage`]), made before the chat starts.
//!
//! A search handed to an agent ([`Brief::find`]) rides the same way: its file
//! holds the search and what this window knows, under an option of its own.

mod error;
mod remote;

pub(crate) use error::Error;
pub(crate) use remote::{Copy, stage};

use sheprd_chat_protocol::Agent;
use std::{io::Write as _, path::PathBuf};

/// The option that names the brief's file to `sheprd-acp`.
pub(crate) const FILE_OPTION: &str = "--brief-file";

/// The variable a Herdr tab's typed line reads the brief's file from.
pub(crate) const FILE_ENV: &str = "SHEPRD_BRIEF_FILE";

/// A brief written to its file, for the chat about to start.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Brief {
    /// The private file holding it, which `sheprd-acp` deletes once read.
    pub(crate) file: PathBuf,
    /// The agent of the chat that asked, when it is one.
    pub(crate) from: Option<Agent>,
    pub(crate) endpoint: sheprd_chat_protocol::EndpointId,
    pub(crate) parent: Option<sheprd_chat_protocol::brief::Delegation>,
    /// The copy a chat on another host reads instead of `file`.
    pub(crate) copy: Option<Copy>,
    /// The file holds a search to look for, not a brief.
    pub(crate) find: bool,
    pub(crate) no_push: bool,
}

impl Brief {
    /// Writes `text` to a new private file. Blocking: run it off the UI
    /// thread.
    pub(crate) fn write(text: &str, from: Option<Agent>) -> Result<Self, Error> {
        Self::keep(text.as_bytes(), from, false)
    }

    /// Writes `find` for a temporary chat that looks for it. Blocking, as
    /// [`Self::write`].
    pub(crate) fn find(find: &sheprd_chat_protocol::find::Find) -> Result<Self, Error> {
        let text = serde_json::to_vec(find).map_err(|error| Error::Write(error.into()))?;
        Self::keep(&text, None, true)
    }

    fn keep(text: &[u8], from: Option<Agent>, find: bool) -> Result<Self, Error> {
        let mut file = tempfile::Builder::new()
            .prefix(if find {
                "sheprd-find-"
            } else {
                "sheprd-brief-"
            })
            .suffix(if find { ".json" } else { ".md" })
            .tempfile()
            .map_err(Error::Create)?;
        file.write_all(text).map_err(Error::Write)?;
        file.as_file().sync_all().map_err(Error::Write)?;
        let (_, file) = file.keep().map_err(|error| Error::Keep(error.error))?;
        Ok(Self {
            file,
            from,
            endpoint: sheprd_chat_protocol::EndpointId::random(),
            parent: None,
            copy: None,
            find,
            no_push: false,
        })
    }

    /// Whether a chat on `target` can read this brief: its file is on this
    /// machine for a local chat, and copied to the host for any other.
    pub(crate) fn readable_on(&self, target: &sheprd_client::ConnectTarget) -> bool {
        match &self.copy {
            None => !target.is_remote(),
            Some(copy) => copy.target == *target,
        }
    }

    /// The file the chat's program reads: the host's copy, else this one.
    pub(crate) fn program_file(&self) -> String {
        match &self.copy {
            Some(copy) => copy.path.clone(),
            None => self.file.to_string_lossy().into_owned(),
        }
    }

    /// Best effort on the background thread that writes or removes this brief.
    /// Chats also work with remote control disabled or an older daemon.
    pub(crate) fn report_launch(&self, label: Option<String>) {
        use sheprd_remote_control::control;
        if let Some(owner) = &self.parent
            && let Ok(dir) = crate::remote::state_dir()
        {
            let request = control::Request::DelegatedLaunch {
                owner: owner.clone(),
                child: self.endpoint.clone(),
                label,
            };
            let _ = control::request(&control::address(&dir), &request);
        }
    }

    /// Deletes the file of a brief whose chat did not start, and its copy
    /// on another host. Blocking.
    pub(crate) fn discard(&self) {
        self.report_launch(None);
        if let Some(copy) = &self.copy {
            copy.remove();
        }
        match std::fs::remove_file(&self.file) {
            // A copied brief's own file is gone once the copy arrived, and
            // a start that failed after queueing may have deleted it too.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(%error, "A brief no chat read stays in the temporary folder");
            }
            Ok(()) => {}
        }
    }

    /// The option that names the file to `sheprd-acp`.
    pub(crate) fn option(&self) -> &'static str {
        if self.find {
            sheprd_chat_protocol::find::FILE_OPTION
        } else if self.no_push {
            // The host probes this exact option before copying a brief.
            "--muted-brief-file"
        } else {
            FILE_OPTION
        }
    }

    /// The program's options for it, before the agent's name.
    pub(crate) fn args(&self) -> Vec<String> {
        let mut args = vec![self.option().to_owned(), self.program_file()];
        if let Some(from) = self.from {
            args.extend(["--brief-from".to_owned(), from.name().to_owned()]);
        }
        args
    }

    /// Puts [`Self::args`] into a program's `argv`, before its last word,
    /// the agent's name.
    pub(crate) fn insert_into(&self, argv: &mut Vec<String>) {
        let at = argv.len().saturating_sub(1);
        argv.splice(at..at, self.args());
    }

    /// [`Self::args`] as a typed line words them, the file read from
    /// [`FILE_ENV`]: `sh` on Unix, PowerShell on Windows.
    pub(crate) fn line_words(&self) -> String {
        let file = if cfg!(windows) {
            format!("$env:{FILE_ENV}")
        } else {
            format!("\"${FILE_ENV}\"")
        };
        let mut words = format!("{} {file} ", self.option());
        if let Some(from) = self.from {
            words.push_str(&format!("--brief-from {} ", from.name()));
        }
        words
    }

    /// [`Self::line_words`] for a host's POSIX shell, whatever this
    /// machine runs: the file is read from [`FILE_ENV`] there.
    pub(crate) fn remote_words(&self) -> String {
        let mut words = format!("{} \"${FILE_ENV}\" ", self.option());
        if let Some(from) = self.from {
            words.push_str(&format!("--brief-from {} ", from.name()));
        }
        words
    }
}

/// A brief a queued chat start holds until its program starts: deleted,
/// with its copy on another host, when dropped, unless the start hands it
/// to the program ([`Self::keep`]).
#[derive(Debug)]
pub(crate) struct Unread(Option<Brief>);

impl Unread {
    pub(crate) fn new(brief: Brief) -> Self {
        Self(Some(brief))
    }

    /// The program started and reads it now; it deletes the file itself.
    pub(crate) fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Unread {
    fn drop(&mut self) {
        if let Some(brief) = self.0.take() {
            // Removing a host's copy blocks on its connection.
            let spawned = std::thread::Builder::new()
                .name("sheprd-brief-discard".into())
                .spawn(move || brief.discard());
            if let Err(error) = spawned {
                tracing::warn!(%error, "A brief no chat read stays in the temporary folder");
            }
        }
    }
}

#[cfg(test)]
mod tests;
