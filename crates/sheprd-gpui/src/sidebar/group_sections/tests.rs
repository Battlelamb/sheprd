use super::*;

/// `path` as an absolute folder on this platform: Windows needs a drive.
fn absolute(path: &str) -> String {
    if cfg!(windows) {
        format!("C:{path}")
    } else {
        path.into()
    }
}

/// `cwd` is also the workspace's id, kept short and the same on every
/// platform for the assertions; the folder itself is made absolute.
fn workspace(cwd: &str, main: Option<&str>, status: AgentStatus) -> Workspace {
    let (folder, main) = (absolute(cwd), main.map(absolute));
    Workspace {
        ahead_behind: None,
        branch: Some("feat".into()),
        cwd: folder.clone(),
        custom_label: false,
        id: cwd.into(),
        keeper: Default::default(),
        label: cwd.rsplit('/').next().unwrap_or(cwd).into(),
        status,
        tabs: Vec::new(),
        tokens: Vec::new(),
        worktree: Some(sheprd_session::Worktree {
            key: format!("{}/.git", main.as_deref().unwrap_or(&folder)),
            label: "repo".into(),
            linked: main.is_some(),
        }),
    }
}

/// `app` with two linked worktrees, and `relay` alone.
fn list() -> Vec<Workspace> {
    vec![
        workspace("/code/app", None, AgentStatus::Idle),
        workspace("/code/app-one", Some("/code/app"), AgentStatus::Blocked),
        workspace("/code/app-two", Some("/code/app"), AgentStatus::Working),
        workspace("/code/relay", None, AgentStatus::Done),
    ]
}

fn ids(workspaces: &[Workspace], entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .map(|(index, depth, _)| format!("{}@{depth}", workspaces[*index].id))
        .collect()
}

#[test]
fn without_members_the_list_is_untouched() -> anyhow::Result<()> {
    let workspaces = list();
    let folders = WorkspaceGroups::default();
    let plain = visible_workspace_rows(&workspaces, &HashSet::new(), &folders);
    let mut groups = Groups::default();
    groups.create_with("Empty", None, None)?;
    for groups in [None, Some(&groups)] {
        let sections = arrange(&workspaces, &HashSet::new(), &folders, groups);
        assert_eq!(sections.rest, plain);
        assert!(sections.sections.is_empty() && sections.headings.is_empty());
    }
    Ok(())
}

#[test]
fn a_worktree_moves_alone_and_the_rest_keeps_its_repository() -> anyhow::Result<()> {
    let workspaces = list();
    let mut groups = Groups::default();
    let week = groups.create_with("This week", Some(GroupIcon::Star), Some(3))?;
    groups.place(&workspaces[1], Some(week));
    groups.place(&workspaces[3], Some(week));
    let sections = arrange(
        &workspaces,
        &HashSet::new(),
        &WorkspaceGroups::default(),
        Some(&groups),
    );
    assert_eq!(
        ids(&workspaces, &sections.sections),
        ["/code/app-one@0", "/code/relay@0"]
    );
    assert_eq!(
        ids(&workspaces, &sections.rest),
        ["/code/app@0", "/code/app-two@1"]
    );
    let Heading::Group(heading) = &sections.headings[0].1 else {
        anyhow::bail!("a group heading first");
    };
    assert_eq!(sections.headings[0].0, 0);
    assert_eq!(heading.count, 2);
    assert_eq!(heading.statuses, [AgentStatus::Blocked, AgentStatus::Done]);
    assert_eq!(sections.headings[1], (2, Heading::Rest));
    Ok(())
}

#[test]
fn a_grouped_project_keeps_its_worktrees_nested_and_folds_away() -> anyhow::Result<()> {
    let workspaces = list();
    let mut groups = Groups::default();
    let parked = groups.create_with("Parked", None, None)?;
    groups.place(&workspaces[0], Some(parked));
    let folders = WorkspaceGroups::default();
    let sections = arrange(&workspaces, &HashSet::new(), &folders, Some(&groups));
    assert_eq!(
        ids(&workspaces, &sections.sections),
        ["/code/app@0", "/code/app-one@1", "/code/app-two@1"]
    );
    assert_eq!(ids(&workspaces, &sections.rest), ["/code/relay@0"]);
    groups.toggle(parked);
    let folded = arrange(&workspaces, &HashSet::new(), &folders, Some(&groups));
    assert!(folded.sections.is_empty());
    assert_eq!(folded.headings.len(), 2, "the folded heading still shows");
    assert_eq!(folded.headings[1], (0, Heading::Rest));
    Ok(())
}
