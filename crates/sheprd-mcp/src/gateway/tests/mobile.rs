use super::*;
use review::{Action, Change, Decision, Stage};

#[test]
fn local_scope_survives_reopen_and_stays_out_of_shared_records() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config::at(dir.path().join("config"));
    let folder = folder_id(dir.path()).unwrap();
    let r = remote();
    config.edit(|s| s.put(None, r.clone())).unwrap();
    let revision = config.read().unwrap().revision(&r).unwrap();
    let change = Change::Update {
        revision: revision.clone(),
        record: Box::new(r.clone()),
        action: Action::Access {
            agents: Default::default(),
            tools: Default::default(),
            policy: Policy {
                future: false,
                separate: true,
                folders: [(folder.clone(), true)].into(),
            },
        },
    };
    config.edit(|s| change.apply(s)).unwrap();
    let s = config.read().unwrap();
    assert_ne!(s.revision(&r).unwrap(), revision);
    assert_eq!(s.find("issues").unwrap(), &r);
    assert!(
        !serde_json::to_string(s.find("issues").unwrap())
            .unwrap()
            .contains(&folder)
    );
    assert!(s.visible(&r, "codex", Some(&folder)));
    assert!(!s.visible(&r, "codex", None));
    assert!(!s.visible(&r, "codex", Some("elsewhere")));
    assert_ne!(s.partition(&r, "codex"), s.partition(&r, "claude"));
    assert!(matches!(
        config.edit(|s| change.apply(s)),
        Err(Error::Changed)
    ));
}

#[test]
fn review_is_private_cancellable_and_claimed_once() {
    let owner = "test-device";
    let change = Change::Sync {
        enabled: true,
        revision: Change::sync_revision(&Settings::default()).unwrap(),
    };
    let submit = || review::submit(owner.into(), change.clone(), Default::default());
    let id = submit().unwrap();
    assert!(submit().is_err());
    assert!(review::active(owner).unwrap() == Some((id, Stage::Pending)));
    assert!(review::status("another", id, true).is_err());
    assert!(review::status(owner, id, true).unwrap() == Stage::Cancelled);
    assert!(review::decide(Decision::Claim(id)).is_err());
    let id = submit().unwrap();
    review::decide(Decision::Claim(id)).unwrap();
    assert!(review::decide(Decision::Claim(id)).is_err());
    assert!(review::status(owner, id, true).unwrap() == Stage::Working);
    review::decide(Decision::Report(id, Stage::Browser)).unwrap();
    review::decide(Decision::Report(id, Stage::Completed)).unwrap();
    assert!(review::active(owner).unwrap().is_none());
    assert!(review::decide(Decision::Decline(id)).is_err());
}

#[cfg(unix)]
#[test]
fn list_call_and_cached_inventory_follow_folder_and_session_rules() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::at(root.path().join("settings"));
    let r = reliability::server("fixture");
    let folder = folder_id(root.path()).unwrap();
    config
        .edit(|s| {
            s.put(None, r.clone())?;
            s.policies.insert(
                r.id,
                Policy {
                    future: false,
                    separate: true,
                    folders: [(folder.clone(), true)].into(),
                },
            );
            Ok(())
        })
        .unwrap();
    let host = Host::new(config.clone());
    let mut first = host.handler("codex".into(), root.path().into());
    let mut second = host.handler("claude".into(), root.path().into());
    let mut denied = host.handler("codex".into(), root.path().join("settings"));
    assert!(denied.tools().is_empty());
    assert_eq!(first.tools()[0].name, "fixture__ping");
    assert_eq!(second.tools()[0].name, "fixture__ping");
    let cache = host.recent().unwrap();
    assert_eq!(cache.inventory.len(), 2);
    assert_ne!(cache.inventory[0].agent, cache.inventory[1].agent);
    assert!(
        cache
            .inventory
            .iter()
            .all(|v| v.folder.as_ref() == Some(&folder))
    );
    config
        .edit(|s| {
            s.policies.get_mut(&r.id).unwrap().folders.clear();
            Ok(())
        })
        .unwrap();
    assert!(first.tools().is_empty());
    assert!(
        second
            .call(Call {
                name: "fixture__ping".into(),
                arguments: Default::default(),
                client: None,
            })
            .is_err()
    );
    assert!(
        host.reconnect("fixture", &cache.inventory[0].revision)
            .is_err()
    );
}

#[test]
fn changing_defaults_or_reusing_processes_may_expand_access() {
    let mut restricted = Policy {
        future: false,
        separate: true,
        ..Default::default()
    };
    let mut broad = Policy::default();
    assert!(restricted.restricts(&broad));
    assert!(!broad.restricts(&restricted));
    restricted.folders.insert("work".into(), true);
    broad.folders.insert("work".into(), false);
    assert!(!restricted.restricts(&broad));
    let mut shared = restricted.clone();
    shared.separate = false;
    assert!(!shared.restricts(&restricted));
}
