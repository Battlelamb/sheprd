use super::commands::{id, window_with_split};
use crate::{
    browser::scope,
    core_terminals::menu::Target,
    menu::Page,
    sidebar::hosted::{Action, Menu},
};
use gpui::TestAppContext;
use sheprd_client::protocol::AgentStatus;
use sheprd_session::{
    Agent as CoreSessionAgent, Keeper, Session, Tab as CoreTab, Workspace as CoreWorkspace,
};

#[gpui::test]
fn core_split_agents_use_saved_pane_names_and_open_core_context_menu(cx: &mut TestAppContext) {
    let (view, cx, tab) = window_with_split(cx, &["t1", "t2"]);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let t1 = id("t1");
            let t2 = id("t2");
            let shown = view.core_terminals.tabs.get_mut(&tab).unwrap();
            shown.names.insert(t1.clone(), "API server".into());
            shown.names.insert(t2.clone(), "Test runner".into());

            let local_scope = scope(&view.endpoints[0]);
            let session = Session {
                focused: Some("cw1".into()),
                workspaces: vec![CoreWorkspace {
                    ahead_behind: None,
                    branch: None,
                    cwd: "/repo".into(),
                    custom_label: false,
                    id: "cw1".into(),
                    keeper: Keeper::App,
                    label: "sheprd".into(),
                    status: AgentStatus::Working,
                    tabs: vec![CoreTab {
                        focused: true,
                        id: tab.number().to_string(),
                        label: "API server".into(),
                        status: AgentStatus::Working,
                    }],
                    tokens: Vec::new(),
                    worktree: None,
                }],
                agents: vec![
                    CoreSessionAgent {
                        focused: true,
                        identity: Some("antigravity".into()),
                        name: "Antigravity".into(),
                        pane: "t1".into(),
                        status: AgentStatus::Working,
                        tab: tab.number().to_string(),
                        workspace: "cw1".into(),
                    },
                    CoreSessionAgent {
                        focused: false,
                        identity: Some("antigravity".into()),
                        name: "Antigravity".into(),
                        pane: "t2".into(),
                        status: AgentStatus::Idle,
                        tab: tab.number().to_string(),
                        workspace: "cw1".into(),
                    },
                ],
            };
            view.set_core_session(local_scope, session);

            // Each split gets its own saved pane name instead of the shared tab label.
            let state = view.hosted_state(cx);
            let agents = state.main["agents"].as_array().unwrap();
            let first = agents.iter().find(|a| a["pane"] == "t1").unwrap();
            let second = agents.iter().find(|a| a["pane"] == "t2").unwrap();
            assert_eq!(first["title"], "API server");
            assert_eq!(second["title"], "Test runner");
            assert_eq!(first["pane_name"], "API server");
            assert_eq!(second["pane_name"], "Test runner");

            // Renaming a split in `shown.names` invalidates Stamp and updates hosted title.
            let before = view.hosted_stamp(cx);
            view.core_terminals
                .tabs
                .get_mut(&tab)
                .unwrap()
                .names
                .insert(t2.clone(), "Migration check".into());
            assert!(
                view.hosted_stamp(cx) != before,
                "renaming a core split must invalidate hosted stamp"
            );
            let state = view.hosted_state(cx);
            let second = state.main["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["pane"] == "t2")
                .unwrap();
            assert_eq!(second["title"], "Migration check");
            let (_, listed) = view
                .panel_agents()
                .into_iter()
                .find(|(_, agent)| agent.id() == "t2")
                .unwrap();
            assert_eq!(
                view.listed_pane_name(&listed, cx).as_deref(),
                Some("Migration check")
            );

            // Right-clicking a core agent routes to `open_core_agent_menu` (Page::CoreMenu).
            view.hosted_action(
                Action::Menu(Menu::Agent {
                    endpoint: Some(crate::endpoint::LOCAL.into()),
                    pane: "t2".into(),
                }),
                window,
                cx,
            );
            assert_eq!(view.menu.page, Some(Page::CoreMenu));
            assert!(view.menu.opening_right_click);
            assert_eq!(
                view.menu.core.as_ref().unwrap().target(),
                &Target::Pane { tab, terminal: t2 }
            );
        });
    });
}

#[gpui::test]
fn a_cleared_pane_name_stops_overriding_the_title_before_the_next_save(cx: &mut TestAppContext) {
    let (view, cx, tab) = window_with_split(cx, &["t1", "t2"]);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let terminal = id("t2");
            let target = Target::Pane {
                tab,
                terminal: terminal.clone(),
            };
            view.set_core_name(&target, Some("Runner".into()), cx);
            view.save_core_panes(cx);
            view.set_core_name(&target, None, cx);
            assert_eq!(view.core_terminals.pane_name(tab, &terminal, cx), None);

            // A window that has not restored the tab still reads the saved name.
            view.forget_core_tabs_for_test();
            assert_eq!(
                view.core_terminals.pane_name(tab, &terminal, cx),
                Some("Runner")
            );
        })
    });
}
