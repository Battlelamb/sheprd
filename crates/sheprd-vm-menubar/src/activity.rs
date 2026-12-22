//! The broker's events in plain words, for the Activity page.

use crate::overview::{Driving, Who};
use sheprd_machine_broker_client::protocol::AuditEntry;

/// One line of activity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub at_ms: u64,
    pub who: Option<Who>,
    /// What they did, as in `took over`.
    pub did: String,
    pub machine: Option<String>,
    /// How many times in a row.
    pub times: u32,
}

/// The newest `limit` lines, about `machine` alone when one is given. The same
/// thing done again and again is one line with a count.
pub fn lines(events: &[AuditEntry], machine: Option<&str>, limit: usize) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for event in events {
        if machine.is_some() && event.machine.as_deref() != machine {
            continue;
        }
        let Some(did) = did(event) else {
            continue;
        };
        let who = event.owner.as_ref().map(|owner| Who::new(owner, false));
        if let Some(last) = lines.last_mut()
            && last.did == did
            && last.who == who
            && last.machine == event.machine
        {
            last.times += 1;
            continue;
        }
        if lines.len() == limit {
            break;
        }
        lines.push(Line {
            at_ms: event.timestamp_ms,
            who,
            did,
            machine: event.machine.clone(),
            times: 1,
        });
    }
    lines
}

impl Line {
    /// `suspended it 2 times`, `took over`.
    pub fn what(&self) -> String {
        if self.times == 1 {
            self.did.clone()
        } else {
            format!("{} {} times", self.did, self.times)
        }
    }

    pub fn subject(&self) -> &str {
        match &self.who {
            Some(who) if who.kind == Driving::You => "You",
            Some(who) => &who.name,
            None => "Sheprd VM",
        }
    }
}

/// The app's own hold on a machine while it starts, copies, or saves it. The
/// person pressed one button: taking the machine and letting go is not news.
pub const BUTTON_OWNER: &str = "vm-menubar-button";

/// `None` for what only the broker cares about.
fn did(event: &AuditEntry) -> Option<String> {
    if matches!(event.action.as_str(), "release" | "take_over")
        && event
            .owner
            .as_ref()
            .is_some_and(|owner| owner.id == BUTTON_OWNER)
    {
        return None;
    }
    let did = match event.action.as_str() {
        // keep-sorted start
        "cancel_install" => "stopped an install",
        "claim" | "received" => "started using it",
        "claim_image" => "made it from an image",
        "configure" => "changed its settings",
        "create_linux" => "started installing Ubuntu",
        "create_macos" => "started installing macOS",
        "delete_image" => "deleted an image",
        "delete_machine" => "deleted it",
        "disconnected" => "was disconnected",
        "disposable_delete" => "was done with a temporary machine, now deleted",
        "emergency_disconnect" => "disconnected all agents",
        "fork" => "duplicated it",
        "hand_back" => "handed it back",
        "handoff" => "handed it to someone else",
        "keep" => "chose to keep it",
        "lease_expired" => "went quiet",
        "parked" => "is waiting for you",
        "pause_for_human" => "asked for you",
        "preempted" => "was replaced",
        "release" => "let go",
        "rename_image" => "renamed an image",
        "rename_machine" => "renamed it",
        "resumed" => "carried on",
        "snapshot" => "saved it as an image",
        "start" => "started it",
        "stop" => "shut it down",
        "stop_force" => "forced it off",
        "suspend" => "suspended it",
        "take_over" => "took over",
        // keep-sorted end
        _ => return None,
    };
    Some(did.to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use sheprd_machine_broker_client::protocol::{Owner, OwnerKind};

    fn event(seq: u64, action: &str, machine: &str) -> AuditEntry {
        AuditEntry {
            seq,
            timestamp_ms: seq,
            action: action.into(),
            machine: Some(machine.into()),
            owner: Some(Owner::new("codex", "Codex", OwnerKind::Agent).unwrap()),
            outcome: "ok".into(),
        }
    }

    #[test]
    fn repeats_are_one_line_and_housekeeping_none() {
        // Newest first, as the history gives them.
        let events = [
            event(6, "start", "dev"),
            event(5, "renew", "dev"),
            event(4, "start", "dev"),
            event(3, "start", "qa"),
            event(2, "suspend", "dev"),
            event(1, "claim", "dev"),
        ];
        let all: Vec<String> = lines(&events, None, 9).iter().map(Line::what).collect();
        assert_eq!(
            all,
            [
                "started it 2 times",
                "started it",
                "suspended it",
                "started using it"
            ]
        );
        let mut button = [event(8, "take_over", "dev"), event(7, "suspend", "dev")];
        for event in &mut button {
            event.owner = Some(Owner::new(BUTTON_OWNER, "Menu bar", OwnerKind::Human).unwrap());
        }
        let pressed: Vec<String> = lines(&button, None, 9).iter().map(Line::what).collect();
        assert_eq!(pressed, ["suspended it"]);

        let dev = lines(&events, Some("dev"), 2);
        assert_eq!(dev.len(), 2);
        assert_eq!(dev[0].at_ms, 6);
        assert_eq!(dev[1].what(), "suspended it");
    }
}
