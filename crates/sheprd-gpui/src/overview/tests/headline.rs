//! What a row is called and what its second line says, from the snapshot.

use crate::{overview::model::headline, sidebar::layout_tests::snapshot};

fn named(
    custom: Option<&str>,
    title: Option<&str>,
    screen: Option<&str>,
) -> (String, Option<String>) {
    let mut shown = snapshot(6);
    let agent = &mut shown.agents[0];
    agent.workspace_id = "w0".into();
    agent.title = title.map(str::to_owned);
    agent.terminal_title_stripped = screen.map(str::to_owned);
    if let Some(label) = custom {
        shown.workspaces[0].label = label.into();
        shown.workspaces[0].custom_label = true;
    }
    let agent = shown.agents[0].clone();
    headline(&shown, &agent, "review")
}

#[test]
fn a_named_workspace_titles_the_row_and_the_latest_prompt_follows() {
    let (title, said) = named(
        Some("I did a PR about improving token usage"),
        None,
        Some("Merge it and monitor the desktop CI"),
    );
    assert_eq!(title, "I did a PR about improving token usage");
    assert_eq!(said.as_deref(), Some("Merge it and monitor the desktop CI"));
}

#[test]
fn a_workspace_named_after_its_branch_does_not_title_the_row() {
    // The fixture's w0 is on branch "main".
    let (title, said) = named(Some("main"), None, Some("Fix the sidebar"));
    assert_eq!(title, "Fix the sidebar");
    assert_eq!(said, None);
}

#[test]
fn the_integration_title_leads_the_terminal_title() {
    let (title, said) = named(None, Some("Mobile interactive review"), Some("ship it"));
    assert_eq!(title, "Mobile interactive review");
    assert_eq!(said.as_deref(), Some("ship it"));
}

#[test]
fn an_agent_saying_nothing_is_called_by_its_name() {
    assert_eq!(named(None, None, None), ("review".to_owned(), None));
}
