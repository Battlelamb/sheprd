//! `pull-requests`: Sheprd on another computer asks this one, over SSH,
//! for the pull request badges its daemon shows, as this computer's own
//! accounts read them.

use super::{options::USAGE, *};
use crate::{
    app::pull_requests,
    control::{
        Request, Response,
        pull_requests::{PullRequests, State, Tone, WorkspacePullRequest},
    },
};

#[test]
fn pull_requests_takes_a_state_directory_alone() {
    assert!(matches!(
        parse(args(&["pull-requests"])).unwrap(),
        Invocation::PullRequests { state_dir: None }
    ));
    assert!(matches!(
        parse(args(&["pull-requests", "--state-dir", "/s"])).unwrap(),
        Invocation::PullRequests { state_dir: Some(dir) } if dir == std::path::Path::new("/s")
    ));
    assert!(parse(args(&["pull-requests", "--device", "d"])).is_err());
    assert!(USAGE.contains("pull-requests [--state-dir DIR]"));
}

#[test]
fn no_daemon_answers_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(pull_requests::read(dir.path()), None);
}

fn shown() -> PullRequests {
    PullRequests {
        boot_id: "boot-1".into(),
        entries: vec![WorkspacePullRequest {
            workspace_id: "w1".into(),
            cwd: "/src/api".into(),
            branch: "fix".into(),
            number: 7,
            url: "https://github.com/acme/api/pull/7".into(),
            tone: Tone::Ready,
            title: "Fix it".into(),
            state: State::Open,
            details: None,
            facts: None,
            head_oid: String::new(),
        }],
        ..PullRequests::default()
    }
}

#[test]
fn the_request_answers_with_the_badges_shown_now() {
    let dir = tempfile::tempdir().unwrap();
    let state = web::tests::state(dir.path());
    let (stop, _) = watch::channel(false);
    assert_eq!(
        control::answer(&state, &stop, Request::ShownPullRequests),
        Response::ShownPullRequests(PullRequests::default())
    );
    state.pull_requests.send_replace(Arc::new(shown()));
    assert_eq!(
        control::answer(&state, &stop, Request::ShownPullRequests),
        Response::ShownPullRequests(shown())
    );
}

#[test]
fn a_title_is_bounded_and_an_older_entry_still_reads() {
    let mut long = shown();
    long.entries[0].title = "x".repeat(513);
    assert!(!long.valid());
    long.entries[0].title = "line\nbreak".into();
    assert!(!long.valid());
    assert!(shown().valid());
    let older: WorkspacePullRequest = serde_json::from_str(
        r#"{"workspace_id":"w1","cwd":"/src/api","branch":"fix","number":7,"url":"https://github.com/acme/api/pull/7","tone":"ready"}"#,
    )
    .unwrap();
    assert!(older.title.is_empty());
    assert_eq!(older.state, State::Unknown);
    // Nothing new is written for an entry that has neither.
    let written = serde_json::to_value(&older).unwrap();
    assert!(written.get("title").is_none() && written.get("state").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_running_daemon_answers_the_verb() {
    let dir = tempfile::tempdir().unwrap();
    let state = web::tests::state(dir.path());
    state.pull_requests.send_replace(Arc::new(shown()));
    let (stop, _) = watch::channel(false);
    control::serve(dir.path(), state, stop).unwrap();
    let path = dir.path().to_owned();
    let answer = tokio::task::spawn_blocking(move || pull_requests::read(&path))
        .await
        .unwrap()
        .expect("the daemon answers");
    assert_eq!(answer, shown());
}
