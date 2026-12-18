use super::{super::traces::trace_hits, *};
use sheprd_client::herdr::AgentKind;
use sheprd_traces::{Session, SessionMatch, Visibility};

fn trace_session(id: &str, host: &str, title: &str, branch: Option<&str>) -> Session {
    Session {
        id: id.into(),
        host_id: format!("host-{host}"),
        host: host.into(),
        agent: AgentKind::Claude,
        native_id: id.into(),
        user: "me".into(),
        title: Some(title.into()),
        model: Some("claude-opus".into()),
        cwd: Some("/code/sheprd".into()),
        branch: branch.map(str::to_owned),
        agent_version: None,
        started_at: Some(1_000),
        updated_at: Some(2_000),
        messages: 4,
        user_messages: 2,
        tool_calls: 1,
        errors: 0,
        tokens_in: 100,
        tokens_out: 200,
        visibility: Visibility::Private,
    }
}

#[test]
fn trace_hits_deduplicates_snapshot_and_db_matches_and_excerpts_snippets() {
    let recent = trace_session("s1", "studio", "Fix OAuth flow", Some("feat/oauth"));
    let fts_only = trace_session("s2", "framework", "Investigate latency", Some("main"));
    let db = vec![
        SessionMatch {
            session: recent.clone(),
            snippet: None,
        },
        SessionMatch {
            session: fts_only.clone(),
            snippet: Some(
                "checked a very long prefix before finding the quic_multiplexer flush bottleneck"
                    .into(),
            ),
        },
    ];

    // Query matching metadata of s1 returns s1 once without duplication.
    let hits = trace_hits("oauth", true, &[&recent], &db[..1], 10);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, Kind::Trace);
    assert_eq!(hits[0].text, "Fix OAuth flow");
    assert_eq!(&hits[0].text[hits[0].range.clone()], "OAuth");
    assert!(hits[0].context.contains("studio"));
    assert!(hits[0].context.contains("feat/oauth"));

    // Multi-word FTS snippet query excerpts and highlights the matched token.
    let hits = trace_hits(
        "quic_multiplexer bottleneck",
        true,
        &[&recent],
        &db[1..],
        10,
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, Kind::Trace);
    assert!(hits[0].text.starts_with(crate::truncate::ELLIPSIS));
    assert_eq!(&hits[0].text[hits[0].range.clone()], "quic_multiplexer");
    assert!(hits[0].context.contains("framework"));
    assert!(hits[0].context.contains("Investigate latency"));
    assert_eq!(hits[0].target, Target::Trace(Box::new(fts_only)));
}
