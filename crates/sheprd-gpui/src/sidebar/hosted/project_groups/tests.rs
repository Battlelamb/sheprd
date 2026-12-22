use super::*;

#[cfg(feature = "moonframe")]
#[test]
fn moving_and_removing_a_group_keeps_the_checkout_and_its_workspace() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut groups = Groups {
        dir: Some(tmp.path().join(DIRECTORY)),
        ..Default::default()
    };
    groups.create("Web")?;
    groups.create("Tools")?;
    let web = groups.entries()[0].id;
    let tools = groups.entries()[1].id;
    let cwd = tmp.path().to_string_lossy();
    groups.assign(&cwd, &cwd, "Dashboard", Some(web));
    groups.assign(&cwd, &cwd, "Dashboard", Some(tools));
    assert_eq!(groups.group_of(&cwd), Some(tools));
    let dir = groups
        .session_dir(tools)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    prepare_session(&dir, tools)?;
    let instructions = fs::read_to_string(dir.join("AGENTS.md"))?;
    assert!(instructions.contains(&tools.to_string()));
    groups.toggle(tools);
    assert!(groups.entries()[1].folded);
    assert!(groups.remove(tools));
    assert_eq!(groups.group_of(&cwd), None);
    assert!(dir.is_dir());
    Ok(())
}

/// `path` as an absolute folder on this platform: Windows needs a drive.
fn absolute(path: &str) -> String {
    if cfg!(windows) {
        format!("C:{path}")
    } else {
        path.into()
    }
}

fn checkout(cwd: &str, main: Option<&str>) -> sheprd_session::Workspace {
    let (cwd, main) = (absolute(cwd), main.map(absolute));
    sheprd_session::Workspace {
        ahead_behind: None,
        branch: Some("feat".into()),
        cwd: cwd.clone(),
        custom_label: false,
        id: cwd.clone(),
        keeper: Default::default(),
        label: "repo".into(),
        status: sheprd_client::protocol::AgentStatus::Idle,
        tabs: Vec::new(),
        tokens: Vec::new(),
        worktree: Some(sheprd_session::Worktree {
            key: format!("{}/.git", main.as_deref().unwrap_or(&cwd)),
            label: "repo".into(),
            linked: main.is_some(),
        }),
    }
}

#[test]
fn a_linked_worktree_sits_apart_from_its_project_or_follows_it() -> anyhow::Result<()> {
    let mut groups = Groups::default();
    let week = groups.create_with("This week", Some(GroupIcon::Star), Some(3))?;
    let parked = groups.create_with("Parked", None, Some(9))?;
    assert_eq!(groups.get(parked).and_then(|group| group.hue), None);
    let main = checkout("/code/repo", None);
    let linked = checkout("/code/repo-feat", Some("/code/repo"));
    groups.place(&main, Some(parked));
    assert_eq!(groups.member(&main), Some((parked, false)));
    assert_eq!(
        groups.member(&linked),
        Some((parked, false)),
        "follows its project"
    );
    groups.place(&linked, Some(week));
    assert_eq!(groups.member(&linked), Some((week, true)));
    assert_eq!(groups.member(&main), Some((parked, false)));
    groups.place(&linked, None);
    assert_eq!(groups.member(&linked), Some((parked, false)));
    Ok(())
}

#[test]
fn groups_rename_reorder_restyle_and_match_names_in_any_case() -> anyhow::Result<()> {
    let mut groups = Groups::default();
    let a = groups.create_with("Alpha", None, None)?;
    let b = groups.create_with("Beta", None, None)?;
    assert_eq!(groups.named(" beta "), Some(b));
    assert!(groups.rename(a, "Release 1.4")?);
    assert!(!groups.rename(a, "Release 1.4")?);
    assert!(groups.rename(a, " \n").is_err());
    assert!(groups.shift(b, true));
    assert!(!groups.shift(b, true), "already first");
    let order: Vec<_> = groups.entries().iter().map(|group| group.id).collect();
    assert_eq!(order, [b, a]);
    groups.set_look(a, Some(GroupIcon::Bell), Some(1));
    let alpha = groups.get(a).ok_or_else(|| anyhow::anyhow!("missing"))?;
    assert_eq!((alpha.icon, alpha.hue), (Some(GroupIcon::Bell), Some(1)));
    Ok(())
}

#[test]
fn files_from_before_marks_and_colors_still_load() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join(FILE);
    let id = Uuid::new_v4();
    fs::write(
        &path,
        format!(r#"{{"groups":[{{"id":"{id}","name":"Web","folded":true}}],"projects":{{}}}}"#),
    )?;
    let saved = Saved::read(&path)?;
    assert_eq!(saved.groups[0].icon, None);
    fs::write(
        &path,
        format!(
            r#"{{"groups":[{{"id":"{id}","name":"Web","folded":true,"hue":7}}],"projects":{{}}}}"#
        ),
    )?;
    assert!(Saved::read(&path).is_err(), "a hue outside the palette");
    Ok(())
}

#[test]
fn a_new_group_takes_a_palette_color_from_its_name() {
    assert!(HUES.contains(&hue_for("Release 1.4")));
    assert_eq!(hue_for("Parked"), hue_for("parked"));
}
