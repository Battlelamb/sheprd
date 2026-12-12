//! The badge's count: who needs an answer, and who finished unseen.

use super::*;
use crate::{
    hub::{ChatRow, Terminal, TerminalAgent, Workspace},
    web::attention::{ChatFacts, Opened},
};
use sheprd_chat_protocol::EndpointId;
use sheprd_client::protocol::AgentStatus;
use std::collections::BTreeSet;

pub(super) fn chat(pane: &str, status: AgentStatus) -> ChatRow {
    ChatRow {
        named: true,
        pane: pane.to_owned(),
        tab: format!("tab-{pane}"),
        endpoint: EndpointId::random(),
        agent: None,
        title: String::new(),
        status,
    }
}

fn terminal(pane: &str, status: AgentStatus) -> Terminal {
    Terminal {
        tab: format!("tab-{pane}"),
        label: String::new(),
        cwd: None,
        panes: Vec::new(),
        zoomed: false,
        agent: Some(TerminalAgent {
            boot: "b".into(),
            name: None,
            status,
            pane: pane.to_owned(),
            title: None,
            // Finished after the marks began: news unless read.
            changed_ms: Some(1),
        }),
        agents: Vec::new(),
        convert: None,
    }
}

pub(super) fn layout(chats: Vec<ChatRow>, terminals: Vec<Terminal>) -> Layout {
    Layout {
        workspaces: vec![Workspace {
            id: "w1".to_owned(),
            label: "work".to_owned(),
            branch: None,
            cwd: "/work".to_owned(),
            session: None,
            worktree: None,
            chats,
            terminals,
        }],
        ..Layout::default()
    }
}

pub(super) fn panes<const N: usize>(names: [&str; N]) -> BTreeSet<String> {
    names.into_iter().map(str::to_owned).collect()
}

/// A chat whose last reply came after the marks began, asking nothing.
fn no_questions(_: &str) -> ChatFacts {
    ChatFacts {
        deferred: false,
        finish: Some(1),
        questions: 0,
    }
}

pub(super) fn finished_at(ms: u64) -> impl Fn(&str) -> ChatFacts {
    move |_| ChatFacts {
        deferred: false,
        finish: Some(ms),
        questions: 0,
    }
}

#[test]
fn finished_blocked_and_asking_agents_count_once_each() {
    let layout = layout(
        vec![
            chat("done", AgentStatus::Done),
            chat("asking", AgentStatus::Working),
            chat("both", AgentStatus::Blocked),
            chat("working", AgentStatus::Working),
            chat("idle", AgentStatus::Idle),
        ],
        vec![
            terminal("term-done", AgentStatus::Done),
            terminal("term-blocked", AgentStatus::Blocked),
            terminal("term-unknown", AgentStatus::Unknown),
        ],
    );
    let questions = |pane: &str| ChatFacts {
        deferred: false,
        // Only chats that finished have a reply.
        finish: (pane == "done").then_some(1),
        questions: match pane {
            "asking" => 1,
            "both" => 3,
            _ => 0,
        },
    };
    assert_eq!(
        Opened::default().needing(&layout, questions),
        panes(["asking", "both", "done", "term-blocked", "term-done"])
    );
}

#[test]
fn opening_a_finished_agent_stops_it_counting_until_it_finishes_again() {
    let opened = Opened::default();
    let done = layout(vec![chat("p", AgentStatus::Done)], Vec::new());
    assert_eq!(opened.needing(&done, finished_at(1)), panes(["p"]));

    opened.open(&done, "p", finished_at(1));
    assert_eq!(opened.needing(&done, finished_at(1)), panes([]));

    let working = layout(vec![chat("p", AgentStatus::Working)], Vec::new());
    assert_eq!(opened.needing(&working, finished_at(1)), panes([]));
    assert_eq!(opened.needing(&done, finished_at(2)), panes(["p"]));
}

#[test]
fn opening_an_agent_still_working_does_not_hide_its_finish() {
    let opened = Opened::default();
    let working = layout(vec![chat("p", AgentStatus::Working)], Vec::new());
    opened.open(&working, "p", finished_at(1));
    let done = layout(vec![chat("p", AgentStatus::Done)], Vec::new());
    assert_eq!(opened.needing(&done, finished_at(2)), panes(["p"]));
}

#[test]
fn opening_does_not_hide_a_question() {
    let opened = Opened::default();
    let blocked = layout(vec![chat("p", AgentStatus::Blocked)], Vec::new());
    opened.open(&blocked, "p", no_questions);
    assert_eq!(opened.needing(&blocked, no_questions), panes(["p"]));
}

#[test]
fn opening_tells_views_of_the_count_once() {
    let opened = Opened::default();
    let mut changed = opened.changed();
    let done = layout(vec![chat("p", AgentStatus::Done)], Vec::new());
    opened.open(&done, "p", no_questions);
    assert!(changed.has_changed().unwrap());
    changed.mark_unchanged();
    opened.open(&done, "p", no_questions);
    assert!(!changed.has_changed().unwrap());
}

#[test]
fn an_agent_that_finishes_in_an_open_view_was_seen() {
    let opened = Opened::default();
    let working = layout(vec![chat("p", AgentStatus::Working)], Vec::new());
    let done = layout(vec![chat("p", AgentStatus::Done)], Vec::new());
    opened.begin(&working, "p", no_questions);
    assert_eq!(opened.needing(&done, no_questions), panes([]));
    opened.end(&done, "p", no_questions);
    assert_eq!(opened.needing(&done, no_questions), panes([]));
}

#[test]
fn a_finish_nothing_asked_about_while_the_view_was_open_was_seen() {
    let opened = Opened::default();
    let working = layout(vec![chat("p", AgentStatus::Working)], Vec::new());
    let done = layout(vec![chat("p", AgentStatus::Done)], Vec::new());
    opened.begin(&working, "p", no_questions);
    opened.end(&done, "p", no_questions);
    assert_eq!(opened.needing(&done, no_questions), panes([]));
}

#[test]
fn an_agent_that_finishes_after_its_last_view_closed_counts() {
    let opened = Opened::default();
    let working = layout(vec![chat("p", AgentStatus::Working)], Vec::new());
    let done = layout(vec![chat("p", AgentStatus::Done)], Vec::new());
    opened.begin(&working, "p", finished_at(1));
    opened.begin(&working, "p", finished_at(1));
    opened.end(&working, "p", finished_at(1));
    assert_eq!(opened.needing(&done, finished_at(2)), panes([]));
    opened.end(&done, "p", finished_at(2));
    let again = Opened::default();
    again.begin(&working, "p", finished_at(1));
    again.end(&working, "p", finished_at(1));
    assert_eq!(again.needing(&done, finished_at(2)), panes(["p"]));
}

#[test]
fn a_chat_that_finished_again_between_two_looks_counts_again() {
    let opened = Opened::default();
    let done = layout(vec![chat("p", AgentStatus::Done)], Vec::new());
    opened.open(&done, "p", finished_at(1));
    assert_eq!(opened.needing(&done, finished_at(1)), panes([]));
    // Nothing saw it working: the only sign is a later finish.
    assert_eq!(opened.needing(&done, finished_at(2)), panes(["p"]));
}

#[test]
fn a_terminal_that_finished_again_between_two_looks_counts_again() {
    let opened = Opened::default();
    let finished = |ms| {
        let mut terminal = terminal("p", AgentStatus::Done);
        if let Some(agent) = &mut terminal.agent {
            agent.changed_ms = Some(ms);
        }
        layout(Vec::new(), vec![terminal])
    };
    opened.open(&finished(1), "p", no_questions);
    assert_eq!(opened.needing(&finished(1), no_questions), panes([]));
    assert_eq!(opened.needing(&finished(2), no_questions), panes(["p"]));
}

#[test]
fn inbox_defer_keeps_unread_without_badging_and_never_hides_questions() {
    let opened = Opened::default();
    let home = layout(vec![chat("p", AgentStatus::Done)], Vec::new());
    let seen = opened.seen(&home, |_| ChatFacts {
        deferred: true,
        ..no_questions("p")
    });
    assert_eq!(seen.unread, panes(["p"]));
    assert!(seen.needing.is_empty());
    assert_eq!(
        opened.needing(&home, |_| ChatFacts {
            deferred: true,
            questions: 1,
            finish: Some(1)
        }),
        panes(["p"])
    );
}
