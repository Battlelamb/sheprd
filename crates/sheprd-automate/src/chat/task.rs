//! Graph workers need a successful summary for this exact prompt, even if
//! another client is also typing. Idle, acceptance and queue removal don't prove it.
use super::*;
#[cfg(unix)]
use sheprd_chat_protocol::{EntryId, EntryKind, TurnEnd};

#[cfg(not(unix))]
pub(crate) fn send(_: &EndpointId, _: &str, _: &str, _: Until<'_>) -> Result<String> {
    Err(Error::UnsupportedPlatform)
}

#[cfg(unix)]
pub(crate) fn send(
    endpoint: &EndpointId,
    key: &str,
    text: &str,
    until: Until<'_>,
) -> Result<String> {
    let (stream, state) = connect_and_snapshot(&address_for(endpoint)?, endpoint.as_str(), until)?;
    if state.binding.as_deref() != Some(key) {
        return Err(Error::ReadOnly);
    }
    if !state.is_idle() || state.queued {
        return Err(Error::Busy);
    }
    send_over(stream, endpoint, key, text, until)
}

#[cfg(unix)]
fn send_over(
    mut stream: UnixStream,
    endpoint: &EndpointId,
    key: &str,
    text: &str,
    until: Until<'_>,
) -> Result<String> {
    let id = CommandId::random();
    let prompt = format!("[Automation task {}]\n{text}", id.0);
    let command = Command::BoundPrompt {
        endpoint: endpoint.clone(),
        key: key.into(),
        idle_only: true,
        text: prompt.clone(),
    };
    check_until(endpoint.as_str(), until)?;
    write_frame(&mut stream, &ClientMessage::Command { id, command })?;
    let mut ack = false;
    let mut done = false;
    let mut started = false;
    let mut latest: Option<EntryId> = None;
    let mut answer = String::new();
    while !ack || !done {
        match read_server_message(&mut stream, endpoint.as_str(), until)? {
            ServerMessage::Ack {
                id: received,
                rejected,
            } if received == id => {
                if let Some(reason) = rejected {
                    return Err(Error::Rejected(reason));
                }
                ack = true;
            }
            ServerMessage::Change { .. } if done => {}
            ServerMessage::Change { change, .. } => match change {
                Change::Push { entry } => match entry.kind {
                    EntryKind::User { text, .. } if !started && text == prompt => started = true,
                    EntryKind::User { .. } => return Err(Error::UnconfirmedTask),
                    EntryKind::Agent { text } if started => {
                        latest = Some(entry.id);
                        answer.clear();
                        append(&mut answer, &text);
                    }
                    EntryKind::Turn(summary) if started && summary.end == TurnEnd::Done => {
                        done = true
                    }
                    EntryKind::Turn(summary) => return Err(Error::TaskEnded(summary.end)),
                    _ => {}
                },
                Change::Append { id, text } if latest == Some(id) => append(&mut answer, &text),
                Change::Replace { entry } if latest == Some(entry.id) => {
                    let EntryKind::Agent { text } = entry.kind else {
                        return Err(Error::UnconfirmedTask);
                    };
                    answer.clear();
                    append(&mut answer, &text);
                }
                Change::Status {
                    status: Status::Failed { .. } | Status::Exited { .. } | Status::Idle,
                }
                | Change::Turn { turn: None }
                    if !done =>
                {
                    return Err(Error::UnconfirmedTask);
                }
                _ => {}
            },
            ServerMessage::Snapshot { .. }
            | ServerMessage::DeltaSnapshot(_)
            | ServerMessage::Bye { .. } => return Err(Error::UnconfirmedTask),
            _ => {}
        }
    }
    Ok(answer)
}

#[cfg(unix)]
fn append(answer: &mut String, text: &str) {
    const LIMIT: usize = 4096;
    if answer.len() + text.len() <= LIMIT {
        answer.push_str(text);
    } else {
        // A later chunk can reveal that an exactly full answer was clipped.
        // Keep a contiguous prefix even when the marker displaces a wide character.
        const MARK: &str = "…";
        let room = LIMIT - MARK.len();
        if answer.len() > room {
            answer.truncate(answer.floor_char_boundary(room));
        } else {
            answer.push_str(&text[..text.floor_char_boundary(room - answer.len())]);
        }
        answer.push_str(MARK);
        while answer.len() < LIMIT {
            answer.push(' ')
        }
    }
}

#[cfg(all(unix, test))]
#[allow(clippy::unwrap_used)]
mod tests;
