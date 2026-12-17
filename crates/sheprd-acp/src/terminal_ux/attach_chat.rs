//! Seamless rich terminal chat attach (`sheprd-acp a <chat>` / `Prefix + s`)
//! reusing `crate::tui`'s view and renderer over a daemon-managed chat endpoint
//! (local socket or remote `multiplex` v3 stream), with identical prefix chords
//! for jumping directly between chats and shells.

use std::{
    io::{BufReader, BufWriter, Write, stdout},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyboardEnhancementFlags, MouseEventKind, PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags,
    },
    execute,
};
use sheprd_chat_protocol::{
    ClientKind, ClientMessage, CommandId, Cursor, REVISION as CHAT_REVISION, ServerMessage,
    VERSION as CHAT_VERSION, read_frame, write_frame,
};
use sheprd_daemon::protocol::{EndpointId, Op, ReplyBody, ThreadId};

use super::{
    AttachOutcome,
    prefix::{KeyOutcome, PrefixAction, PrefixKey, PrefixStateMachine},
    transport::{HostClient, StreamCloseGuard},
};
use crate::tui::{
    render,
    view::{Out, Received, View, program_status, terminal_title},
};

const POLL_INTERVAL: Duration = Duration::from_millis(25);
const ANIMATION_FRAME: Duration = Duration::from_millis(100);
const MSG_QUEUE: usize = 2048;

struct ChatBridge {
    inbound: Receiver<ServerMessage>,
    outbound: Sender<ClientMessage>,
    _guard: StreamCloseGuard,
}

impl ChatBridge {
    fn connect(
        host: &mut HostClient,
        endpoint_id: &EndpointId,
        since: Option<Cursor>,
    ) -> Result<Self> {
        let pair = host.open_chat_stream(endpoint_id)?;
        let (reader, writer, guard) = pair.into_parts();
        let mut writer = BufWriter::new(writer);
        let mut reader = BufReader::new(reader);

        let hello = ClientMessage::Hello {
            client: ClientKind::Cli,
            revision: CHAT_REVISION,
            since,
            version: CHAT_VERSION,
            drafts: false,
            auth: false,
            viewed: true,
            initial_tail: 0,
            lazy_media: false,
        };
        write_frame(&mut writer, &hello).context("failed to send chat Hello")?;

        match read_frame::<_, ServerMessage>(&mut reader).context("failed to read chat Welcome")? {
            Some(ServerMessage::Welcome { .. }) => {}
            Some(ServerMessage::Bye { reason }) => {
                return Err(anyhow!("chat worker refused attach: {reason:?}"));
            }
            _ => {
                return Err(anyhow!("chat worker closed before Welcome"));
            }
        }

        let (in_tx, in_rx) = bounded::<ServerMessage>(MSG_QUEUE);
        let (out_tx, out_rx) = bounded::<ClientMessage>(256);

        thread::Builder::new()
            .name(format!("attach-chat-in-{}", endpoint_id.as_str()))
            .spawn(move || {
                while let Ok(Some(msg)) = read_frame::<_, ServerMessage>(&mut reader) {
                    if in_tx.send(msg).is_err() {
                        break;
                    }
                }
            })
            .context("failed to spawn chat reader thread")?;

        thread::Builder::new()
            .name(format!("attach-chat-out-{}", endpoint_id.as_str()))
            .spawn(move || {
                while let Ok(msg) = out_rx.recv() {
                    if write_frame(&mut writer, &msg).is_err() {
                        break;
                    }
                }
            })
            .context("failed to spawn chat writer thread")?;

        Ok(Self {
            inbound: in_rx,
            outbound: out_tx,
            _guard: guard,
        })
    }

    fn send_command(&self, command: sheprd_chat_protocol::Command) -> bool {
        let id = CommandId::random();
        self.outbound
            .send(ClientMessage::Command { command, id })
            .is_ok()
    }
}

/// Attaches the rich chat TUI to a daemon-managed chat (`thread_id` / `endpoint_id`).
pub(crate) fn run(
    host: &mut HostClient,
    thread_id: ThreadId,
    endpoint_id: &EndpointId,
    prefix: PrefixKey,
) -> Result<AttachOutcome> {
    // Wake the chat worker if it is hibernated or stopped, updating the active endpoint if needed.
    let active_endpoint = match host.call(Op::WakeChat { thread_id }) {
        Ok(ReplyBody::Chat(record)) => record.endpoint_id,
        _ => endpoint_id.clone(),
    };

    let mut bridge = ChatBridge::connect(host, &active_endpoint, None)?;
    let mut terminal = ratatui::try_init()?;
    let mut out = stdout();
    let _ = execute!(out, EnableBracketedPaste);
    let _ = execute!(out, EnableMouseCapture);
    let keyboard = matches!(
        crossterm::terminal::supports_keyboard_enhancement(),
        Ok(true)
    );
    if keyboard {
        let _ = execute!(
            out,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }

    let result = event_loop(&mut terminal, host, &active_endpoint, &mut bridge, prefix);

    if keyboard {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(out, DisableMouseCapture);
    let _ = execute!(out, DisableBracketedPaste);
    let _ = write!(out, "\x1b]7501;state=clear\x1b\\\x1b]2;\x1b\\");
    let _ = out.flush();
    ratatui::restore();

    result
}

fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    host: &mut HostClient,
    endpoint_id: &EndpointId,
    bridge: &mut ChatBridge,
    prefix: PrefixKey,
) -> Result<AttachOutcome> {
    let mut view = View::default();
    let mut prefix_sm = PrefixStateMachine::new(prefix);
    let mut tick = 0_usize;
    let mut last_tick = Instant::now();
    let mut reported_status = None;
    let mut reported_title = None;

    loop {
        // Drain all currently available chat server messages before drawing.
        let mut needs_resync = false;
        loop {
            match bridge.inbound.try_recv() {
                Ok(message) => match view.receive(message) {
                    Received::Applied => {}
                    Received::Resync => {
                        needs_resync = true;
                        break;
                    }
                    Received::Closed(reason) => {
                        return Ok(AttachOutcome::SessionEnded(format!(
                            "chat ended ({reason:?})"
                        )));
                    }
                },
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    return Ok(AttachOutcome::Disconnected(
                        "chat stream disconnected".to_owned(),
                    ));
                }
            }
        }
        if needs_resync {
            *bridge = ChatBridge::connect(host, endpoint_id, None)?;
            continue;
        }

        let status = program_status(&view.transcript);
        let title = terminal_title(&view.transcript);
        if reported_status != Some(status) || reported_title != title {
            let mut out = stdout();
            if reported_status != Some(status) {
                reported_status = Some(status);
                let _ = write!(out, "\x1b]7501;state={status}:app=herdr-acp\x1b\\");
            }
            if reported_title != title {
                if let Some(title) = &title {
                    let _ = write!(out, "\x1b]2;{title}\x1b\\");
                }
                reported_title = title;
            }
            let _ = out.flush();
        }

        if status == "working" && last_tick.elapsed() >= ANIMATION_FRAME {
            tick = tick.wrapping_add(1);
            last_tick = Instant::now();
        }

        terminal.draw(|frame| render::draw(frame, &mut view, tick))?;

        if !event::poll(POLL_INTERVAL)? {
            continue;
        }
        match event::read()? {
            Event::Key(key) => match prefix_sm.feed_key(key) {
                KeyOutcome::Consumed => {}
                KeyOutcome::Action(action) => match action {
                    PrefixAction::Detach => return Ok(AttachOutcome::Detached),
                    PrefixAction::OpenSwitcher => return Ok(AttachOutcome::OpenSwitcher),
                    PrefixAction::NewSession => return Ok(AttachOutcome::NewSession),
                    PrefixAction::NextSession => return Ok(AttachOutcome::NextSession),
                    PrefixAction::PrevSession => return Ok(AttachOutcome::PrevSession),
                    PrefixAction::ScrollbackMode | PrefixAction::ClaimSize => {}
                },
                KeyOutcome::Forward(key) => match view.key(key) {
                    Some(Out::Quit(_)) => return Ok(AttachOutcome::Detached),
                    Some(Out::Command(command)) => {
                        if !bridge.send_command(command) {
                            return Ok(AttachOutcome::Disconnected(
                                "chat stream disconnected".to_owned(),
                            ));
                        }
                    }
                    None => {}
                },
            },
            Event::Paste(text) => view.paste(&text),
            Event::Mouse(mouse) => {
                if matches!(
                    mouse.kind,
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                ) {
                    view.mouse(mouse.kind);
                }
            }
            _ => {}
        }
    }
}
