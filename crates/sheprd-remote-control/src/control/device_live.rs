//! Phone-facing device handles are random per attachment. Raw simulator or
//! emulator identifiers and tool paths never cross this boundary.
pub use super::browser_live::Answer;
use super::{DeviceId, changes::AskId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub pane: String,
    pub label: String,
    pub ios: bool,
    pub managed: bool,
}

impl Session {
    pub fn valid(&self) -> bool {
        uuid::Uuid::parse_str(&self.id).is_ok()
            && [&self.label, &self.pane]
                .iter()
                .all(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: AskId,
    pub boot: String,
    pub target: String,
    pub device: DeviceId,
    pub name: String,
    pub command: Command,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub session: String,
    pub pane: String,
    pub frame: u64,
    pub action: Action,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Watch {},
    Frame {},
    Claim {},
    Release {},
    Stop {},
    Tap {
        x: u16,
        y: u16,
    },
    Swipe {
        x: u16,
        y: u16,
        end_x: u16,
        end_y: u16,
    },
    Insert {
        text: String,
    },
    Rotate {},
}

impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Device action (private)")
    }
}

impl Action {
    pub fn input(&self) -> bool {
        matches!(
            self,
            Self::Tap { .. } | Self::Swipe { .. } | Self::Insert { .. } | Self::Rotate {}
        )
    }
    pub fn valid(&self) -> bool {
        match self {
            Self::Tap { x, y } => *x < 10000 && *y < 10000,
            Self::Swipe { x, y, end_x, end_y } => {
                [x, y, end_x, end_y].into_iter().all(|v| *v < 10000) && (x, y) != (end_x, end_y)
            }
            Self::Insert { text } => {
                !text.is_empty() && text.len() <= 512 && !text.chars().any(char::is_control)
            }
            _ => true,
        }
    }
}
impl Command {
    pub fn valid(&self) -> bool {
        self.session.len() == 36
            && uuid::Uuid::parse_str(&self.session).is_ok()
            && !self.pane.is_empty()
            && self.pane.len() <= 256
            && self.action.valid()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_is_closed_bounded_and_redacted() {
        assert!(!Action::Tap { x: 10000, y: 0 }.valid());
        assert!(
            Action::Swipe {
                x: 1,
                y: 2,
                end_x: 3,
                end_y: 9999
            }
            .valid()
        );
        assert!(
            !Action::Swipe {
                x: 1,
                y: 2,
                end_x: 1,
                end_y: 2
            }
            .valid()
        );
        assert!(
            !Action::Insert {
                text: "x".repeat(513)
            }
            .valid()
        );
        assert!(
            !format!(
                "{:?}",
                Action::Insert {
                    text: "sensitive".into()
                }
            )
            .contains("sensitive")
        );
        assert!(serde_json::from_str::<Action>(r#"{"kind":"rotate","serial":"other"}"#).is_err());
        assert!(serde_json::from_str::<Action>(r#"{"kind":"shell"}"#).is_err());
    }
}
