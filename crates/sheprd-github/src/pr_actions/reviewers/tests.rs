use super::*;
use serde_json::json;

fn user(login: &str) -> Value {
    json!({"__typename": "User", "id": format!("U_{login}"), "login": login,
        "name": null, "avatarUrl": "https://avatars.githubusercontent.com/u/1?s=64"})
}

fn review(state: &str, author: Value) -> Value {
    json!({"state": state, "author": author})
}

fn response(requested: Vec<Value>, opinions: Vec<Value>, latest: Vec<Value>) -> Value {
    let requested: Vec<Value> = requested
        .into_iter()
        .map(|reviewer| json!({"requestedReviewer": reviewer}))
        .collect();
    json!({"data": {"repository": {"pullRequest": {
        "id": "PR_1", "author": {"login": "author"},
        "reviewRequests": {"nodes": requested},
        "latestOpinionatedReviews": {"nodes": opinions},
        "latestReviews": {"nodes": latest},
    }}}})
}

fn verdicts(response: &Value) -> Vec<(String, Verdict)> {
    parse(response, "PR_1")
        .unwrap()
        .into_iter()
        .map(|reviewer| (reviewer.login, reviewer.verdict))
        .collect()
}

#[test]
fn each_reviewer_stands_once_where_they_last_decided() {
    let found = verdicts(&response(
        vec![user("again"), json!({"__typename": "Team"}), Value::Null],
        vec![
            review("CHANGES_REQUESTED", user("again")),
            review("APPROVED", user("maya")),
            review("DISMISSED", user("gone")),
        ],
        vec![
            review("COMMENTED", user("Maya")),
            review("COMMENTED", user("author")),
            review("COMMENTED", user("jonas")),
        ],
    ));
    assert_eq!(
        found,
        [
            ("again".to_owned(), Verdict::Waiting),
            ("maya".to_owned(), Verdict::Approved),
            ("jonas".to_owned(), Verdict::Commented),
        ]
    );
}

#[test]
fn an_app_cannot_be_asked_again_and_untrusted_fields_are_dropped() {
    let bot = json!({"__typename": "Bot", "id": "BOT_1", "login": "greptile-apps",
        "avatarUrl": "https://example.com/in/1"});
    let mut odd = user("odd");
    odd["id"] = json!("not an id\n");
    odd["name"] = json!("Odd\u{202e}\n Name");
    let found = parse(
        &response(
            vec![],
            vec![],
            vec![review("COMMENTED", bot), review("APPROVED", odd)],
        ),
        "PR_1",
    )
    .unwrap();
    assert!(found[0].bot);
    assert_eq!((&found[0].id, &found[0].avatar), (&None, &None));
    assert_eq!(found[1].id, None);
    assert_eq!(found[1].name, "Odd Name");
}

#[test]
fn another_pull_requests_reviewers_are_refused() {
    assert!(parse(&response(vec![], vec![], vec![]), "PR_2").is_err());
}

#[test]
fn unresolved_conversations_belong_to_who_started_them() {
    let thread = |login: &str, resolved: bool| json!({"isResolved": resolved, "comments": {"nodes": [{"author": user(login)}]}});
    let mut answer = response(
        vec![],
        vec![
            review("APPROVED", user("bob")),
            review("DISMISSED", user("cara")),
        ],
        vec![review("COMMENTED", user("alice"))],
    );
    answer["data"]["repository"]["pullRequest"]["reviewThreads"] = json!({"nodes": [
        thread("alice", true),
        thread("bob", false),
        thread("bob", false),
        thread("cara", false),
        thread("author", false),
        {"isResolved": false, "comments": {"nodes": [{"author": null}]}},
    ]});
    let found: Vec<_> = parse(&answer, "PR_1")
        .unwrap()
        .into_iter()
        .map(|reviewer| (reviewer.login, reviewer.verdict, reviewer.unresolved))
        .collect();
    assert_eq!(
        found,
        [
            ("bob".to_owned(), Verdict::Approved, 2),
            ("alice".to_owned(), Verdict::Commented, 0),
            ("cara".to_owned(), Verdict::Commented, 1),
        ]
    );
}
