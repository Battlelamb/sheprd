//! A delegated chat's pull requests, listed in the chat that started it too:
//! an orchestrator's rail then shows what the agents it spawned opened or
//! pushed to. The child adds each to its parent over the parent's attach
//! socket, as `sheprd chat pr add` does, once per pull request, on a thread
//! of its own so the session never waits on another chat.

use std::{
    collections::VecDeque,
    io::{BufReader, BufWriter, Write},
    path::Path,
    time::{Duration, Instant},
};

use sheprd_chat_protocol::{
    ClientKind, ClientMessage, Command, CommandId, EndpointId, PullRequest, PullRequestAction,
    REVISION, Rejection, ServerMessage, VERSION, endpoint_address, read_frame, write_frame,
};
use sheprd_client::private_endpoint::Connection;

/// How long the parent has to answer, from connecting to its last message.
const WAIT: Duration = Duration::from_secs(5);
/// Messages read past while waiting for the answer: a working parent
/// streams its changes to every client.
const MAX_MESSAGES: usize = 4096;
/// Pull requests remembered as sent; the oldest make room.
const MAX_SENT: usize = 64;

/// The chat that delegated this one, and what was sent to it.
#[derive(Debug)]
pub(in crate::session) struct Parent {
    endpoint: EndpointId,
    sent: VecDeque<String>,
}

impl Parent {
    pub(in crate::session) fn new(endpoint: EndpointId) -> Self {
        Self {
            endpoint,
            sent: VecDeque::new(),
        }
    }

    /// Whether `pull` is one this chat created or pushed to and has not sent
    /// yet; if so, it is now remembered as sent.
    fn take(&mut self, pull: &PullRequest) -> bool {
        let touched = pull.actions.iter().any(|action| {
            matches!(
                action,
                PullRequestAction::Created | PullRequestAction::Pushed
            )
        });
        if !touched || self.sent.contains(&pull.url) {
            return false;
        }
        if self.sent.len() == MAX_SENT {
            self.sent.pop_front();
        }
        self.sent.push_back(pull.url.clone());
        true
    }

    /// Adds `pull` to the parent's list in the background, when this chat
    /// created or pushed to it and has not sent it before. A parent that is
    /// gone, elsewhere, or refuses is left alone.
    pub(in crate::session) fn forward(&mut self, pull: &PullRequest) {
        if !self.take(pull) {
            return;
        }
        let Some(address) = endpoint_address(&self.endpoint) else {
            return;
        };
        let url = pull.url.clone();
        // This chat's own list has it either way; the parent's is a courtesy,
        // and the program has no log a failure here could go to.
        let _ = std::thread::Builder::new()
            .name("sheprd-parent-pull".into())
            .spawn(move || add(&address, &url));
    }
}

/// Asks the chat at `address` to add `url` to its pull requests, waiting for
/// its answer. Blocking.
fn add(address: &Path, url: &str) -> std::io::Result<()> {
    let command = Command::AddPullRequest {
        url: url.to_owned(),
    };
    match ask(address, CommandId::random(), command)? {
        Some(rejection) => Err(std::io::Error::other(format!("{rejection:?}"))),
        None => Ok(()),
    }
}

/// Greets the chat at `address` as a command-line client, sends it `command`,
/// and returns why it refused, if it did. Blocking.
pub(in crate::session) fn ask(
    address: &Path,
    id: CommandId,
    command: Command,
) -> std::io::Result<Option<Rejection>> {
    let connection = Connection::connect(address, WAIT)?;
    let (mut reader, writer, _closer) = connection.split()?;
    reader.set_timeout(Some(WAIT))?;
    let mut reader = BufReader::new(reader);
    let mut writer = BufWriter::new(writer);
    let hello = ClientMessage::Hello {
        client: ClientKind::Cli,
        initial_tail: 0,
        lazy_media: false,
        revision: REVISION,
        since: None,
        version: VERSION,
        drafts: false,
        auth: false,
        viewed: false,
    };
    let command = ClientMessage::Command { command, id };
    write_frame(&mut writer, &hello).map_err(std::io::Error::other)?;
    write_frame(&mut writer, &command).map_err(std::io::Error::other)?;
    writer.flush()?;
    let deadline = Instant::now() + WAIT;
    for _ in 0..MAX_MESSAGES {
        if Instant::now() >= deadline {
            break;
        }
        match read_frame(&mut reader).map_err(std::io::Error::other)? {
            Some(ServerMessage::Ack {
                id: acked,
                rejected,
            }) if acked == id => return Ok(rejected),
            Some(ServerMessage::Bye { .. }) | None => break,
            Some(_) => {}
        }
    }
    Err(std::io::ErrorKind::TimedOut.into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn pull(number: u64, actions: Vec<PullRequestAction>) -> PullRequest {
        let mut pull =
            PullRequest::parse(&format!("https://github.com/o/r/pull/{number}")).unwrap();
        pull.actions = actions;
        pull
    }

    #[test]
    fn only_pull_requests_the_chat_opened_or_pushed_to_go_once_each() {
        let mut parent = Parent::new(EndpointId::random());
        assert!(!parent.take(&pull(1, Vec::new())), "only mentioned");
        assert!(parent.take(&pull(1, vec![PullRequestAction::Created])));
        assert!(
            !parent.take(&pull(1, vec![PullRequestAction::Pushed])),
            "sent already"
        );
        assert!(parent.take(&pull(2, vec![PullRequestAction::Pushed])));
    }

    #[cfg(unix)]
    #[test]
    fn the_parent_chat_is_asked_to_add_it_and_its_answer_is_read() {
        use sheprd_client::private_endpoint::Listener;
        let dir = tempfile::tempdir().unwrap();
        let address = dir.path().join("parent.sock");
        let listener = Listener::bind(&address).unwrap();
        let parent = std::thread::spawn(move || {
            let (reader, writer, _closer) = listener.accept().unwrap().split().unwrap();
            let mut reader = BufReader::new(reader);
            let mut writer = BufWriter::new(writer);
            let hello: ClientMessage = read_frame(&mut reader).unwrap().unwrap();
            assert!(matches!(
                hello,
                ClientMessage::Hello {
                    client: ClientKind::Cli,
                    ..
                }
            ));
            let Some(ClientMessage::Command {
                command: Command::AddPullRequest { url },
                id,
            }) = read_frame(&mut reader).unwrap()
            else {
                panic!("an AddPullRequest command");
            };
            let ack = ServerMessage::Ack { id, rejected: None };
            write_frame(&mut writer, &ack).unwrap();
            writer.flush().unwrap();
            url
        });
        add(&address, "https://github.com/o/r/pull/7").unwrap();
        assert_eq!(parent.join().unwrap(), "https://github.com/o/r/pull/7");
        assert!(
            add(
                &dir.path().join("gone.sock"),
                "https://github.com/o/r/pull/7"
            )
            .is_err()
        );
    }

    #[test]
    fn what_was_sent_is_bounded() {
        let mut parent = Parent::new(EndpointId::random());
        for number in 1..=(MAX_SENT as u64 + 1) {
            assert!(parent.take(&pull(number, vec![PullRequestAction::Created])));
        }
        assert_eq!(parent.sent.len(), MAX_SENT);
        assert!(
            parent.take(&pull(1, vec![PullRequestAction::Created])),
            "the oldest made room"
        );
    }
}
