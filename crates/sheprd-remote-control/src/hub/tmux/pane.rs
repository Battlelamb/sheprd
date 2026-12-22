//! Herdr's pane API for a phone's tmux terminals: reads, keys, pastes, and
//! closing, each one `tmux` command. A tab's layout, its splits, zoom, and
//! names, is Sheprd's saved tab, which phones change through its keeper
//! (`super::arrange`), never here: those requests are refused.

use crate::hub::{ApiMethod, Error, Hub, Layout, Result};
use serde_json::{Value, json};
use sheprd_backend::{Backend, TerminalId};
use sheprd_tmux::{Capture, Tmux};

/// The history lines a read gives when it names none, as Herdr's does.
const RECENT_LINES: usize = 1000;

/// One request a tmux terminal answers.
#[derive(Debug, Eq, PartialEq)]
enum Request {
    Read {
        id: TerminalId,
        capture: Capture,
        colors: bool,
    },
    Keys {
        id: TerminalId,
        keys: Vec<String>,
    },
    Paste {
        id: TerminalId,
        text: String,
    },
    /// Ends every terminal of a pane or a tab, its program with it.
    Close(Vec<TerminalId>),
}

impl Hub {
    /// Answers `method` for the tmux terminal or tab `params` name, as
    /// Herdr would; one the layout does not list is refused.
    pub(in crate::hub) async fn tmux_call(
        &self,
        method: ApiMethod,
        params: Value,
    ) -> Result<Value> {
        let request = request(method, &params, &self.layout())?;
        let tmux = self.tmux.clone();
        tokio::task::spawn_blocking(move || answer(&tmux, request))
            .await
            .map_err(|_| Error::NotConnected)?
    }
}

fn answer(tmux: &Tmux, request: Request) -> Result<Value> {
    match request {
        Request::Read {
            id,
            capture,
            colors,
        } => {
            let read = tmux.capture(&id, capture, colors)?;
            // The history's size stands for the lines pushed into it, which
            // the view's next read passes back as `since`.
            return Ok(json!({"read": {
                "text": read.text,
                "history": read.history,
                "scroll": read.up,
                "lines": read.history,
            }}));
        }
        Request::Keys { id, keys } => tmux.send_keys(&id, &keys)?,
        Request::Paste { id, text } => tmux.paste(&id, &text)?,
        Request::Close(ids) => {
            for id in ids {
                tmux.kill(&id)?;
            }
        }
    }
    Ok(json!({}))
}

fn request(method: ApiMethod, params: &Value, layout: &Layout) -> Result<Request> {
    let pane = || listed_pane(params["pane_id"].as_str(), layout);
    match method {
        ApiMethod::PaneRead => {
            let count = |key: &str| {
                params[key]
                    .as_u64()
                    .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
            };
            let capture = match params["source"].as_str() {
                Some("recent") => Capture::Recent {
                    lines: count("lines").unwrap_or(RECENT_LINES),
                },
                _ => Capture::Screen {
                    up: count("scroll").unwrap_or(0),
                    since: count("since"),
                },
            };
            Ok(Request::Read {
                id: pane()?,
                capture,
                colors: params["format"].as_str() != Some("text"),
            })
        }
        ApiMethod::PaneSendKeys => {
            let keys = params["keys"]
                .as_array()
                .ok_or(Error::Response)?
                .iter()
                .map(|key| key.as_str().and_then(tmux_key).ok_or(Error::Response))
                .collect::<Result<_>>()?;
            Ok(Request::Keys { id: pane()?, keys })
        }
        ApiMethod::PaneSendText => Ok(Request::Paste {
            id: pane()?,
            text: params["text"].as_str().ok_or(Error::Response)?.to_owned(),
        }),
        ApiMethod::PaneClose => Ok(Request::Close(vec![pane()?])),
        ApiMethod::TabClose => {
            let tab = params["tab_id"].as_str().ok_or(Error::UnknownChat)?;
            let ids = tab_panes(tab, layout);
            if ids.is_empty() {
                return Err(Error::UnknownChat);
            }
            Ok(Request::Close(ids))
        }
        _ => Err(Error::TmuxAction),
    }
}

/// The tmux terminal of a pane the layout lists, a terminal's or a chat's.
fn listed_pane(pane: Option<&str>, layout: &Layout) -> Result<TerminalId> {
    let pane = pane.ok_or(Error::Response)?;
    if layout.terminal(pane).is_none() && layout.chat(pane).is_none() {
        return Err(Error::UnknownChat);
    }
    terminal_id(pane).ok_or(Error::UnknownChat)
}

pub(in crate::hub) fn terminal_id(pane: &str) -> Option<TerminalId> {
    pane.strip_prefix("tmux:")
        .and_then(|id| TerminalId::new(id).ok())
        .filter(TerminalId::is_tmux)
}

/// The tmux terminals of the tab `tab` the layout lists: a terminal tab's
/// panes, or a chat's own.
fn tab_panes(tab: &str, layout: &Layout) -> Vec<TerminalId> {
    let workspaces = layout.workspaces.iter();
    let terminals = workspaces
        .clone()
        .flat_map(|workspace| &workspace.terminals)
        .filter(|terminal| terminal.tab == tab)
        .flat_map(|terminal| terminal.panes.iter().map(|pane| pane.pane.as_str()));
    let chats = workspaces
        .flat_map(|workspace| &workspace.chats)
        .filter(|chat| chat.tab == tab)
        .map(|chat| chat.pane.as_str());
    terminals.chain(chats).filter_map(terminal_id).collect()
}

/// A key in Herdr's syntax (`ctrl+c`, `enter`, `f5`, `a`) as tmux names it.
fn tmux_key(key: &str) -> Option<String> {
    let mut parts: Vec<&str> = key.split('+').collect();
    let name = parts.pop()?;
    // `ctrl++`: the key is the separator itself.
    let name = if name.is_empty() && parts.last() == Some(&"") {
        parts.pop();
        "+"
    } else {
        name
    };
    let mut prefix = String::new();
    let mut shift = false;
    for part in parts {
        match part {
            "ctrl" => prefix.push_str("C-"),
            "alt" => prefix.push_str("M-"),
            "shift" => shift = true,
            _ => return None,
        }
    }
    let base = match name {
        "backspace" => "BSpace",
        "down" => "Down",
        "enter" => "Enter",
        "esc" => "Escape",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "tab" if shift => return Some(format!("{prefix}BTab")),
        "tab" => "Tab",
        "backtick" => "`",
        "minus" => "-",
        "plus" => "+",
        "slash" => "/",
        "space" => "Space",
        name if name.len() > 1 && name.starts_with('f') => {
            let number: u8 = name[1..].parse().ok()?;
            if !(1..=12).contains(&number) {
                return None;
            }
            return Some(format!(
                "{prefix}{}F{number}",
                if shift { "S-" } else { "" }
            ));
        }
        name if name.chars().count() == 1 => {
            let c = name.chars().next()?;
            if c.is_control() {
                return None;
            }
            // A shifted letter is its capital, as a keyboard types it.
            let c = if shift { c.to_ascii_uppercase() } else { c };
            return Some(format!("{prefix}{c}"));
        }
        _ => return None,
    };
    Some(format!("{prefix}{}{base}", if shift { "S-" } else { "" }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
