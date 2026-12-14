use crate::reviews::threads::{Thread, apply, reconcile};
use serde_json::json;
use sheprd_review::{
    ChatInsights, Finding, FindingKind, FindingStatus, PullRequestTarget, Severity,
};

fn target() -> PullRequestTarget {
    PullRequestTarget::from_url("https://github.com/o/r/pull/1391", None)
        .unwrap_or_else(|error| panic!("invalid pull request fixture: {error}"))
}

fn pair(path: &str, title: &str, start: u32, end: u32) -> (Finding, Thread) {
    let row = Finding {
        id: format!("provider-{start}"),
        title: title.into(),
        body: String::new(),
        severity: Severity::P2,
        kind: FindingKind::Review,
        status: FindingStatus::Open,
        file_path: Some(path.into()),
        line_start: Some(start),
        line_end: Some(end),
        repository: Some("o/r".into()),
        pr_number: Some(1391),
        url: None,
        suggested_code: None,
        rule: None,
        created_at: None,
    };
    let thread = serde_json::from_value(json!({
        "path":path, "originalStartLine":start,"originalLine":end,
        "line":null,"startLine":null,"isResolved":true,
        "comments":{"nodes":[{
            "author":{"__typename":"Bot","login":"greptile-apps"},
            "url":format!("https://github.com/o/r/pull/1391#discussion_r{start}"),
            "body":format!("<a href=\"\"><img alt=\"P2\"></a> **{title}**\n\nDetails")
        }]}
    }))
    .unwrap_or_else(|error| panic!("invalid GitHub thread fixture: {error}"));
    (row, thread)
}

#[test]
fn original_ranges_resolve_once_and_reopened_threads_return_to_fix_all() {
    let (mut rows, mut threads): (Vec<_>, Vec<_>) = [
        pair("server/sheprd.rs", "Larger attachments fail", 499, 502),
        pair(
            "Relay/RelayProxy.swift",
            "Networking breaks the iOS requirement",
            12,
            16,
        ),
        pair(
            "relay-smoke/host.rs",
            "Helper messages lack checked fields",
            102,
            107,
        ),
        pair(
            "server/sheprd.rs",
            "Relay failures lose their cause",
            298,
            304,
        ),
        pair(
            "settings/main.luau",
            "Pairing errors blame the helper",
            366,
            368,
        ),
    ]
    .into_iter()
    .unzip();
    threads[0].start_line = Some(499);
    threads[0].line = Some(610);
    threads[1].start_line = Some(12);
    threads[1].line = Some(16);
    let mut alias = rows[0].clone();
    alias.id = "499".into();
    alias.line_start = None;
    rows.push(alias);
    apply(&mut rows, &target(), &threads);
    let mut insights = ChatInsights::default();
    insights.set_findings(rows.clone());
    assert_eq!(insights.total_open(), 0);
    assert_eq!(insights.resolved_findings.len(), 5);
    threads[2].is_resolved = false;
    apply(&mut rows, &target(), &threads);
    insights.set_findings(rows);
    assert_eq!(insights.total_open(), 1);
    assert_eq!(insights.review_findings[0].line_start, Some(102));
    assert_eq!(insights.resolved_findings.len(), 4);
}

#[test]
fn ambiguous_threads_security_and_unrelated_reports_are_untouched() {
    let (row, thread) = pair("a", "Title", 1, 2);
    let mut rows = vec![row.clone(); 5];
    rows[0].kind = FindingKind::Security;
    rows[1].pr_number = Some(1);
    rows[2].title = "Other".into();
    rows[3].line_start = Some(3);
    rows[4].url = Some("https://github.com/o/r/pull/1391#discussion_r9".into());
    apply(&mut rows, &target(), std::slice::from_ref(&thread));
    assert!(rows.iter().all(|r| r.status == FindingStatus::Open));
    let (_, mut other) = pair("a", "Title", 1, 2);
    other.is_resolved = false;
    rows.push(row);
    apply(&mut rows, &target(), &[thread, other]);
    assert_eq!(rows.len(), 6);
    assert!(rows.iter().all(|r| r.status == FindingStatus::Open));
    let mut insights = ChatInsights::default();
    insights.set_findings(rows);
    reconcile(&mut insights, &[target()], None);
    assert!(insights.incomplete);
    assert_eq!(insights.total_open(), 6);
}
