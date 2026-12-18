use super::*;
use crate::cli::{Command, parse};
use std::ffi::OsString;

#[test]
fn graph_commands_are_strict() {
    let args = |words: &[&str]| parse(words.iter().map(OsString::from));
    assert_eq!(
        args(&["graph", "show", "abc", "--json"]).unwrap(),
        Command::Graph {
            action: Action::Show("abc".into()),
            json: true
        }
    );
    assert!(args(&["graph", "submit", "a", "--hash", "abc"]).is_err());
    assert!(args(&["graph", "cancel"]).is_err());
    assert!(args(&["graph", "submit", "a", "b"]).is_err());
}

#[test]
fn graph_cycles_duplicates_and_missing_dependencies_are_refused() {
    for after in [vec!["a"], vec!["b"], vec!["missing"], vec!["c", "c"]] {
        let node = |name: &str, deps: Vec<&str>| Node {
            name: name.into(),
            script: "test".into(),
            after: deps.into_iter().map(str::to_owned).collect(),
        };
        let mut m = Manifest {
            id: "example".into(),
            tasks: vec![node("a", after), node("b", vec!["a"]), node("c", vec![])],
        };
        assert!(m.validate().is_err());
        m.tasks[0].after.clear();
        m.validate().unwrap();
        m.tasks[1].name = "a".into();
        assert!(m.validate().is_err());
    }
}

#[test]
fn graph_review_requires_exact_approved_bound_manual_script() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    let db = Store::open(&dir.path().join("test.db")).unwrap();
    let repo = dir.path().canonicalize().unwrap();
    db.add_repo(repo.to_str().unwrap(), 1).unwrap();
    let scripts = crate::paths::repository_scripts(&repo);
    std::fs::create_dir_all(&scripts).unwrap();
    let file = scripts.join("a.luau");
    let manifest = repo.join("example.json");
    std::fs::write(
        &manifest,
        r#"{"id":"example","tasks":[{"name":"a","script":".herdr/automations/a.luau"}]}"#,
    )
    .unwrap();
    let script = r#"
sheprd.caps { agents_per_run = 1, tokens_per_day = 2000000, wall_time = "1h" }
sheprd.manual({ name = "review" }, function()
    chat_task { cwd = "/repo", branch = "main", workspace = "w1", harness = "codex", chat = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", prompt = "Check changes" }
end)
"#;
    std::fs::write(&file, script).unwrap();
    assert!(matches!(
        review(&paths, &db, &manifest),
        Err(Error::NotApproved(_))
    ));
    db.approve(
        file.to_str().unwrap(),
        &Source::read(&file).unwrap().hash,
        "test",
        1,
    )
    .unwrap();
    let plan = review(&paths, &db, &manifest).unwrap();
    assert!(plan.text.contains("Check changes"));
    std::fs::write(&file, script.replace("chat = ", "watch_invalid = ")).unwrap();
    assert!(review(&paths, &db, &manifest).is_err());
}
