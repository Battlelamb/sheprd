use super::*;

fn sample() -> Server {
    Server {
        name: "sample".into(),
        command: Some("fixture-command".into()),
        args: vec!["private-argument".into()],
        enabled: true,
        ..Default::default()
    }
}

#[test]
fn reductions_are_immediate_but_all_agents_requires_review() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::at(root.path().join("config"));
    let record = gateway::Record::new(sample());
    config.edit(|s| s.put(None, record.clone())).unwrap();
    let revision = || {
        let s = config.read().unwrap();
        s.revision(s.find("sample").unwrap()).unwrap()
    };
    let original = revision();
    let update = |agents, revision| {
        execute(
            &config,
            "fixture".into(),
            Folders::new(),
            Request::Access {
                id: record.id,
                revision,
                agents,
                tools: Default::default(),
                policy: Policy::default(),
            },
        )
    };
    assert!(
        update(["codex".into()].into(), original.clone())
            .unwrap()
            .stage
            == Stage::Completed
    );
    assert!(matches!(
        update(Default::default(), original),
        Err(Error::Changed)
    ));
    let pending = update(Default::default(), revision()).unwrap();
    assert!(pending.stage == Stage::Pending);
    assert!(
        !config
            .read()
            .unwrap()
            .find("sample")
            .unwrap()
            .server
            .allows("claude")
    );
    assert!(review::status("fixture", pending.id.unwrap(), true).unwrap() == Stage::Cancelled);
    let result = execute(
        &config,
        "fixture".into(),
        Folders::new(),
        Request::Remove {
            id: record.id,
            revision: revision(),
        },
    )
    .unwrap();
    assert!(result.stage == Stage::Completed);
    assert!(config.read().unwrap().active().next().is_none());
}

#[cfg(unix)]
#[test]
fn disconnected_overview_contains_no_targets_or_arguments() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::at(root.path().join("config"));
    config
        .edit(|s| s.put(None, gateway::Record::new(sample())))
        .unwrap();
    let data = snapshot(&config, Folders::new(), Default::default()).unwrap();
    assert!(!data.online);
    assert!(!data.features.contains(&"add"));
    let text = serde_json::to_string(&data).unwrap();
    assert!(!text.contains("fixture-command"));
    assert!(!text.contains("private-argument"));
}

#[test]
fn proposals_reject_secret_fields_and_unknown_folders() {
    assert!(
        serde_json::from_str::<Request>(r#"{"op":"import","ids":["a"],"token":"value"}"#).is_err()
    );
    let mut server = sample();
    server.args.push("--token".into());
    assert!(validate_draft(&server).is_err());
    server.args.clear();
    server.env.insert("VALUE".into(), "value".into());
    assert!(validate_draft(&server).is_err());
    let old = Policy::default();
    let mut proposed = old.clone();
    proposed.folders.insert("unknown".into(), false);
    assert!(check_policy(&proposed, &old, &Folders::new()).is_err());
    assert!(check_policy(&proposed, &proposed, &Folders::new()).is_ok());
}
