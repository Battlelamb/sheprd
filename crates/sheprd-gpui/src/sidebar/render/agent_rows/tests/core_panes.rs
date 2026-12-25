use super::*;
use crate::core_terminals::{
    menu::Target,
    panes::Panes,
    tests::commands::{id, window_with_split},
};
use sheprd_backend::{AgentStatus, RunState, TerminalInfo};
use sheprd_session::{CoreTab, CoreWorkspace, Session};

fn info(terminal: &str, title: &str) -> TerminalInfo {
    TerminalInfo {
        agent: AgentStatus::Working,
        cwd: None,
        foreground: None,
        id: id(terminal),
        labels: Default::default(),
        name: Some("Codex".into()),
        reporter: None,
        state: RunState::Running,
        title: Some(title.into()),
    }
}

#[gpui::test]
fn split_agent_rows_keep_renames_separate_from_terminal_and_tab_titles(cx: &mut TestAppContext) {
    let (view, cx, tab) = window_with_split(cx, &["t1", "t2"]);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let first = info("t1", "Review tests");
            let second = info("t2", "Fix styles");
            let (panes, _) = view.core_terminals.tab_layout(tab).unwrap();
            let split = CoreTab {
                id: tab.number(),
                panes,
                title: "Release",
                workspace_id: "w1",
            };
            // The tab token appears in a workspace with multiple tabs.
            let other = Panes::single(id("t3"));
            let session = Session::core(
                [CoreWorkspace {
                    branch: None,
                    cwd: "/repo",
                    custom_label: false,
                    id: "w1",
                    label: "Repo",
                    worktree: None,
                }],
                [
                    split,
                    CoreTab {
                        id: split.id + 1,
                        panes: &other,
                        title: "Shell",
                        ..split
                    },
                ],
                None,
                |terminal| {
                    [&first, &second]
                        .into_iter()
                        .find(|info| &info.id == terminal)
                },
            );
            view.set_core_session_for_test(session);
            let row = |view: &SheprdWindow, cx: &App, info: &TerminalInfo| {
                let mut core = view
                    .listed_core_agents(0)
                    .unwrap()
                    .agents
                    .into_iter()
                    .find(|core| core.agent.pane == info.id.as_str())
                    .unwrap();
                // Supply the terminal report without connecting a daemon.
                core.info = Some(info);
                view.agent_row_content(0, &Listed::Core(core), None, cx)
                    .unwrap()
            };
            let target = Target::Pane {
                tab,
                terminal: first.id.clone(),
            };
            view.set_core_name(&target, Some("Backend".into()), cx);
            view.set_core_name(
                &Target::Pane {
                    tab,
                    terminal: second.id.clone(),
                },
                Some("Frontend".into()),
                cx,
            );
            view.config.usage.inline = false;
            assert_eq!(row(view, cx, &first).pane.as_deref(), Some("Backend"));
            assert_eq!(row(view, cx, &second).pane.as_deref(), Some("Frontend"));

            view.config.usage.inline = true;
            view.config.sidebar_layout.agents = toml::from_str(
                r#"rows = [["pane", "terminal_title", "terminal_title_stripped", "tab"]]"#,
            )
            .unwrap();
            let check = |row: AgentContent, pane: &str, title: &str| {
                assert_eq!(row.pane.as_deref(), Some(pane));
                let texts: Vec<_> = row.lines[0]
                    .iter()
                    .map(|token| token.kind.text().unwrap().as_str())
                    .collect();
                assert_eq!(texts, [pane, title, title, "Release"]);
            };
            check(row(view, cx, &first), "Backend", "Review tests");
            view.set_core_name(&target, Some("API".into()), cx);
            check(row(view, cx, &first), "API", "Review tests");
            let latest = info("t1", "Run checks");
            check(row(view, cx, &latest), "API", "Run checks");
            view.set_core_name(&target, None, cx);
            check(row(view, cx, &latest), "Run checks", "Run checks");
            check(row(view, cx, &second), "Frontend", "Fix styles");
        })
    });
}
