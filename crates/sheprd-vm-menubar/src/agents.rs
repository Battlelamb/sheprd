//! The access keys agents connect with, as the Agents page lists them.

use crate::{
    clock::Clock,
    overview::{Driving, Who},
};
use chrono::TimeZone;
use sheprd_machine_broker::TokenSummary;
use sheprd_machine_broker_client::protocol::AuditEntry;

const MINUTE_MS: u64 = 60 * 1000;

/// One key, and when and where it was last used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub id: String,
    pub name: String,
    pub icon: &'static str,
    pub used: String,
}

/// The keys that still let an agent in, the last used first. `events` says
/// which project a key was last used from.
pub fn keys<Tz: TimeZone>(
    tokens: &[TokenSummary],
    events: &[AuditEntry],
    clock: &Clock<Tz>,
    now_ms: u64,
) -> Vec<Key> {
    let mut tokens: Vec<&TokenSummary> = tokens.iter().filter(|token| !token.revoked).collect();
    tokens.sort_by_key(|token| std::cmp::Reverse((token.last_used_unix, token.created_at_unix)));
    tokens
        .into_iter()
        .filter_map(|token| {
            let owner = token.to_owner().ok()?;
            let who = Who::new(&owner, false);
            // Newest first, so the first one found is the last use.
            let place = events
                .iter()
                .filter_map(|event| event.owner.as_ref())
                .find(|user| user.id == owner.id)
                .map(|user| Who::new(user, false))
                .filter(|user| user.kind == Driving::Agent)
                .and_then(|user| user.place);
            let used = match token.last_used_unix {
                Some(at) => used(at.saturating_mul(1000), clock, now_ms),
                None => "Not used yet".to_owned(),
            };
            Some(Key {
                id: token.id.clone(),
                name: who.name,
                icon: who.icon,
                used: match place {
                    Some(place) => format!("{used} from {}", place.label()),
                    None => used,
                },
            })
        })
        .collect()
}

/// `Used just now`, `Used 4 min ago`, or `Last used Yesterday 17:05`. The
/// broker notes a use at most once a minute.
fn used<Tz: TimeZone>(at_ms: u64, clock: &Clock<Tz>, now_ms: u64) -> String {
    match now_ms.saturating_sub(at_ms) / MINUTE_MS {
        0 | 1 => "Used just now".to_owned(),
        minutes @ 2..=59 => format!("Used {minutes} min ago"),
        _ => format!("Last used {}", clock.moment(at_ms, now_ms)),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use chrono::Utc;
    use sheprd_machine_broker_client::protocol::{OwnerContext, OwnerKind};

    const CLOCK: Clock<Utc> = Clock {
        zone: Utc,
        twelve_hour: false,
    };
    /// Noon.
    const NOW: u64 = 1_800_014_400_000;

    fn token(id: &str, label: &str, minutes_ago: Option<u64>) -> TokenSummary {
        TokenSummary {
            id: id.into(),
            label: label.into(),
            owner_kind: OwnerKind::Agent,
            created_at_unix: 0,
            revoked: false,
            last_used_unix: minutes_ago.map(|minutes| NOW / 1000 - minutes * 60),
        }
    }

    #[test]
    fn keys_say_when_and_from_which_project_they_were_used() {
        let context = OwnerContext::new("forecast", Some("week-view".into())).unwrap();
        let claude = token("a1", "Claude Code", Some(4));
        let events = [AuditEntry {
            seq: 1,
            timestamp_ms: NOW,
            action: "claim".into(),
            machine: Some("dev".into()),
            owner: Some(claude.to_owner().unwrap().with_context(Some(context))),
            outcome: "ok".into(),
        }];
        let mut gone = token("d4", "Gemini", Some(0));
        gone.revoked = true;
        let tokens = [
            token("c3", "New agent", None),
            token("b2", "Cursor", Some(180)),
            claude,
            gone,
        ];
        let listed: Vec<(String, String)> = keys(&tokens, &events, &CLOCK, NOW)
            .into_iter()
            .map(|key| (key.name, key.used))
            .collect();
        let expected = [
            ("Claude Code", "Used 4 min ago from forecast / week-view"),
            ("Cursor", "Last used 9:00"),
            ("New agent", "Not used yet"),
        ];
        assert_eq!(
            listed,
            expected.map(|(name, used)| (name.to_owned(), used.to_owned()))
        );
    }
}
