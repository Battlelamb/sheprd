//! Made-up agents for native captures and tests.

use super::items::{Item, Kind, Steps};
use crate::{
    agent_answers::{Answer, Request},
    chat::{Route, Surface, Target, next_steps::Chip},
    overview::{Key, Open, Row, State},
};
use gpui::WindowId;
use sheprd_chat_protocol::{Command, EndpointId, EntryId, PermissionId};
use std::time::{Duration, SystemTime};

// i18n: data
pub(super) fn samples(window: WindowId) -> Vec<Item> {
    let target = |pane: &str| Target {
        endpoint: EndpointId::random(),
        existing: None,
        pane_id: pane.into(),
        route: Route::Local,
        surface: Surface::Herdr,
    };
    let request = |pane: &str, text: &str, detail: Option<&str>, answers: &[&str]| {
        Kind::Asks(Request {
            chat: pane.into(),
            target: target(pane),
            epoch: uuid::Uuid::nil(),
            permission: PermissionId(1),
            text: text.into(),
            detail: detail.map(str::to_owned),
            answers: answers
                .iter()
                .map(|label| Answer {
                    label: (*label).into(),
                    command: Command::Cancel,
                    allows: None,
                })
                .collect(),
        })
    };
    let item =
        |pane: &str, agent: &str, project: &str, branch: &str, host: &str, minutes: u64| Item {
            window,
            row: Row {
                key: Key::Agent {
                    endpoint: "local".into(),
                    checkout: project.into(),
                    agent: pane.into(),
                },
                state: State::Blocked,
                title: project.into(),
                said: None,
                detail: agent.into(),
                identity: Some(agent.to_lowercase()),
                workspace: project.into(),
                branch: Some(branch.into()),
                place: Default::default(),
                doing: None,
                host: host.into(),
                endpoint: "local".into(),
                since: Some(SystemTime::now() - Duration::from_secs(minutes * 60)),
                pr: None,
                open: Open::Pane {
                    endpoint: "local".into(),
                    pane: pane.into(),
                    tab: "t".into(),
                    workspace: "w".into(),
                },
                muted: false,
            },
            kind: Kind::Waits { chat: false },
            context: None,
        };
    vec![
        Item {
            kind: request(
                "p1",
                "`git commit -am \"Set alert thresholds\"` (+1 more line)", // i18n: data
                Some("git commit -am \"Set alert thresholds\"\ngit push -u origin feat/storm-alerts"), // i18n: data
                &["Allow once", "Always allow git here", "Deny"], // i18n: data
            ),
            context: Some("All 214 tests pass. I want to push before opening the pull request.".into()), // i18n: data
            ..item("p1", "Claude", "forecast", "feat/storm-alerts", "studio", 4) // i18n: data
        },
        Item {
            kind: request(
                "p2",
                "Where should the rate-limit counters live?", // i18n: data
                None,
                &[
                    "Redis, shared by every instance", // i18n: data
                    "A Postgres table, written in the request's own transaction so that nothing is lost", // i18n: data
                    "In memory, per instance", // i18n: data
                ],
            ),
            context: Some("The API runs on three instances, so counters kept in memory would let a client try three times as often.".into()), // i18n: data
            ..item("p2", "Codex", "acme-api", "fix/login-rate-limit-per-account-and-ip", "This Mac", 2) // i18n: data
        },
        item("p3", "OpenCode", "website", "main", "mini", 1), // i18n: data
        {
            let mut item = item("p4", "Claude", "sheprd", "chore/bump-gpui-kit", "This Mac", 0); // i18n: data
            item.row.state = State::Done;
            item.row.title = "Bump gpui-kit to 1.0.0".into(); // i18n: data
            item.context = Some("Two call sites needed the new focus API; 412 tests pass. Nothing is committed yet.".into()); // i18n: data
            let chip = |label: &str| Chip {
                label: label.into(),
                text: label.into(),
                shortcut: None,
            };
            item.kind = Kind::Finished(Some(Steps {
                target: target("p4"),
                entry: EntryId(1),
                chips: vec![chip("Commit and open a PR"), chip("Check it on Linux too")], // i18n: data
            }));
            item
        },
    ]
}
