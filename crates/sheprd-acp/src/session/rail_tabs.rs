//! Tabs in the chat right sidebar. The agent writes a tab's Luau to a file
//! in the chat's own folder and publishes it with its `rail_tab_write`
//! tool; the program keeps each version as a file, and clients load the
//! source when they show the tab, so it never enters the conversation. The
//! person closes, reopens, and turns tabs on with the rail's **+** button.
//! What the agent should know of them rides on the next prompt's note
//! ([`note`]).

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use super::{ConnId, Session, Update};
use sheprd_chat_protocol::{
    Change, Command, CommandId, RailTab, RailTabs, Rejection, ServerMessage, rail_tab,
};

impl<R: FnMut(Update)> Session<R> {
    /// Keeps tab files in `dir`, which only the person may read.
    pub(crate) fn keep_rail_tabs(&mut self, dir: PathBuf) {
        if create_private(&dir.join(".versions")).is_ok() {
            self.rail_tabs_dir = Some(dir);
        }
    }

    /// Carries out one rail tab command.
    pub(super) fn rail_tab_command(&mut self, command: Command) -> Result<(), Rejection> {
        match command {
            Command::WriteRailTab { id, title } => self.write_rail_tab(id, &title),
            Command::CloseRailTab { id } => {
                if self
                    .transcript
                    .rail_tabs
                    .open
                    .iter()
                    .any(|tab| tab.id == id)
                {
                    self.emit(Change::RailTabClose { id });
                }
                Ok(())
            }
            Command::ReopenRailTab { id } => {
                let tabs = &self.transcript.rail_tabs;
                if !tabs.closed.iter().any(|tab| tab.id == id) {
                    return Ok(());
                }
                if tabs.open.len() >= rail_tab::MAX_OPEN {
                    return Err(Rejection::TooManyRailPanels);
                }
                self.emit(Change::RailTabReopen { id });
                Ok(())
            }
            Command::SetRailTabs { on } => {
                if self.transcript.rail_tabs.on != on {
                    self.emit(Change::RailTabsOn { on });
                }
                Ok(())
            }
            _ => Err(Rejection::Other),
        }
    }

    /// Publishes tab `id` from the agent's file: a new version, kept as a
    /// file of its own, when its source changed; the title alone otherwise.
    fn write_rail_tab(&mut self, id: String, title: &str) -> Result<(), Rejection> {
        let dir = self.rail_tabs_dir.clone().ok_or(Rejection::Unsupported)?;
        if !sheprd_chat_protocol::rail::valid_id(&id) {
            return Err(Rejection::InvalidRailPanel);
        }
        let source = read_source(&rail_tab::file(&dir, &id)).ok_or(Rejection::InvalidRailPanel)?;
        let hash = sheprd_chat_protocol::sha256_hex(source.as_bytes());
        let tabs = &self.transcript.rail_tabs;
        let known = tabs.get(&id);
        let version = match known {
            Some(tab) if tab.hash == hash => tab.version,
            Some(tab) => tab.version.saturating_add(1),
            None => 1,
        };
        let tab = RailTab {
            id,
            title: title.trim().to_owned(),
            version,
            hash,
        };
        if !tab.fits() {
            return Err(Rejection::InvalidRailPanel);
        }
        if known.is_none() && tabs.open.len() >= rail_tab::MAX_OPEN {
            return Err(Rejection::TooManyRailPanels);
        }
        // An unchanged tab is still announced: the agent finished it, and
        // it takes the place of the empty tab **+** opened.
        if known.is_none_or(|known| known.version != version) {
            keep_version(&rail_tab::version_file(&dir, &tab.id, version), &source)
                .map_err(|_| Rejection::Other)?;
            if let Some(old) = version.checked_sub(rail_tab::MAX_VERSIONS) {
                let _ = fs::remove_file(rail_tab::version_file(&dir, &tab.id, old));
            }
        }
        self.emit(Change::RailTabWrite { tab: Box::new(tab) });
        Ok(())
    }

    /// Answers `Command::LoadRailTab` with the source of tab `id`'s current
    /// version, to `conn` only.
    pub(super) fn load_rail_tab(&mut self, conn: ConnId, command: CommandId, id: String) {
        let tab = self.transcript.rail_tabs.get(&id).cloned();
        let source = tab
            .as_ref()
            .zip(self.rail_tabs_dir.as_deref())
            .and_then(|(tab, dir)| {
                read_source(&rail_tab::version_file(dir, &tab.id, tab.version)).filter(|source| {
                    sheprd_chat_protocol::sha256_hex(source.as_bytes()) == tab.hash
                })
            });
        let hash = tab.map(|tab| tab.hash).unwrap_or_default();
        self.send_to(
            conn,
            ServerMessage::RailTabSource {
                id: command,
                tab: id,
                hash,
                source,
            },
        );
        self.send_to(
            conn,
            ServerMessage::Ack {
                id: command,
                rejected: None,
            },
        );
    }
}

/// The Luau in `path`, when it is a nonblank UTF-8 file within the limit.
fn read_source(path: &Path) -> Option<String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    // The agent writes this folder: a link must not publish another file
    // to every client, and a FIFO must not hold the chat.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK,
    );
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut source = String::new();
    file.take(rail_tab::MAX_SOURCE as u64 + 1)
        .read_to_string(&mut source)
        .ok()?;
    (source.len() <= rail_tab::MAX_SOURCE && !source.trim().is_empty()).then_some(source)
}

/// Keeps `source` as `copy` through a new file renamed into place, so a
/// link the agent left at `copy` or as the folder is not written through.
fn keep_version(copy: &Path, source: &str) -> std::io::Result<()> {
    let dir = copy.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut file, source.as_bytes())?;
    file.persist(copy).map_err(|error| error.error)?;
    Ok(())
}

fn create_private(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// What the agent hears of `tabs` with a prompt: whether the person turned
/// tabs on, which are open, and which they closed. `None` when
/// there is nothing to say.
pub(crate) fn note(tabs: &RailTabs, dir: Option<&Path>) -> Option<String> {
    if tabs.is_empty() {
        return None;
    }
    let names = |list: &[RailTab]| {
        list.iter()
            .map(|tab| format!("`{}` ({})", tab.id, tab.title))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut text = if tabs.on {
        String::from(
            "The person pressed + in the chat's right pane and got an empty tab; what goes there \
             is theirs to choose. When they ask for something to see or use, such as a chart, a \
             view, or a tool, show it there with the `rail_tab_write` tool, updating a tab by its \
             id rather than opening a new one for the same thing. Do not write a tab they did \
             not ask for.",
        )
    } else {
        String::from(crate::context::RAIL_TABS_OFF)
    };
    if !tabs.open.is_empty() {
        text.push_str(&format!("\nOpen tabs: {}.", names(&tabs.open)));
        if let Some(dir) = dir {
            text.push_str(&format!(
                " Each one's Luau is the file `{}`: edit it, then call `rail_tab_write` again.",
                rail_tab::file(dir, "ID").display()
            ));
        }
    }
    if !tabs.closed.is_empty() {
        text.push_str(&format!(
            "\nThe person closed: {}. Do not write those again unless they ask.",
            names(&tabs.closed)
        ));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{RailTab, RailTabs, note, rail_tab};

    fn tab(id: &str) -> RailTab {
        RailTab {
            id: id.to_owned(),
            title: id.to_uppercase(),
            version: 1,
            hash: "0".repeat(64),
        }
    }

    #[test]
    fn the_note_says_what_the_person_wants_and_closed() {
        assert_eq!(note(&RailTabs::default(), None), None);
        let tabs = RailTabs {
            on: true,
            open: vec![tab("bench")],
            closed: vec![tab("logo")],
        };
        let dir = std::path::Path::new("/state/c1.tabs");
        let text = note(&tabs, Some(dir)).unwrap_or_default();
        assert!(text.contains("pressed +"));
        assert!(text.contains("`bench` (BENCH)"));
        let file = rail_tab::file(dir, "ID");
        assert!(text.contains(&file.display().to_string()), "{text}");
        assert!(text.contains("closed: `logo` (LOGO). Do not write those again"));
        let off = RailTabs {
            closed: vec![tab("logo")],
            ..RailTabs::default()
        };
        assert!(
            note(&off, None)
                .unwrap_or_default()
                .contains("turned the right pane's tabs off")
        );
    }
}
