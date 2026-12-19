use super::{
    super::sessions::{SessionEntry, search_sessions},
    *,
};
use crate::sidebar::AgentTarget;
use sheprd_client::protocol::AgentStatus;

fn entry<'a>(
    endpoint_id: &'a str,
    host_label: &'a str,
    name: &'a str,
    identity: Option<&'a str>,
    workspace: Option<&'a str>,
    tab: Option<&'a str>,
) -> SessionEntry<'a> {
    SessionEntry {
        endpoint_id,
        host_label,
        name,
        titles: Vec::new(),
        pane: None,
        identity,
        workspace,
        tab,
        status: AgentStatus::Working,
        target: AgentTarget::Pane(format!("pane-{name}")),
    }
}

#[test]
fn matches_live_sessions_by_name_pane_tab_identity_and_workspace() {
    let mut with_pane = entry(
        "local",
        "MacBook",
        "Antigravity",
        Some("antigravity"),
        Some("sheprd"),
        Some("main"),
    );
    with_pane.pane = Some("debug-tls".into());
    let second = entry(
        "studio",
        "studio.lan",
        "Fix OAuth refresh",
        Some("codex"),
        Some("moonframe"),
        Some("oauth-tab"),
    );
    let entries = [with_pane, second];

    let by_name = search_sessions("oauth refresh", true, &entries, 10);
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name[0].kind, Kind::Session);
    assert_eq!(by_name[0].text, "Fix OAuth refresh");
    assert_eq!(by_name[0].range, 4..17);
    assert_eq!(
        by_name[0].context,
        "studio.lan · moonframe · oauth-tab · codex"
    );
    assert_eq!(by_name[0].status, Some(AgentStatus::Working));

    let by_pane = search_sessions("debug-tls", false, &entries, 10);
    assert_eq!(by_pane.len(), 1);
    assert_eq!(by_pane[0].text, "debug-tls");
    assert_eq!(by_pane[0].context, "Antigravity · sheprd · main");

    let by_identity = search_sessions("codex", true, &entries, 10);
    assert_eq!(by_identity.len(), 1);
    assert_eq!(by_identity[0].text, "Fix OAuth refresh · codex");
    assert_eq!(&by_identity[0].text[by_identity[0].range.clone()], "codex");

    let by_workspace = search_sessions("moonframe", false, &entries, 10);
    assert_eq!(by_workspace.len(), 1);
    assert_eq!(by_workspace[0].text, "moonframe");
    assert_eq!(
        by_workspace[0].context,
        "Fix OAuth refresh · oauth-tab · codex"
    );
}
