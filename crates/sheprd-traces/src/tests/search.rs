use super::*;
use crate::SearchQuery;
use rusqlite::params;

fn seed_store() -> Store {
    let store = Store::in_memory().unwrap();
    let db = &store.connection;
    for (id, label) in [("h-work", "studio"), ("h-home", "framework")] {
        db.execute(
            "INSERT INTO hosts(host_id,label,os,kind) VALUES (?1,?2,'linux','peer')",
            [id, label],
        )
        .unwrap();
    }
    for (id, host_id, agent, title, cwd, branch, model, updated_at) in [
        (
            "s-meta",
            "h-work",
            "claude",
            "Fix OAuth refresh flow",
            "/code/sheprd",
            "feat/oauth-refresh",
            "claude-opus",
            300,
        ),
        (
            "s-fts",
            "h-home",
            "codex",
            "Investigate latency",
            "/code/moonframe",
            "main",
            "gpt-5",
            200,
        ),
        (
            "s-old",
            "h-work",
            "pi",
            "Refactor parser",
            "/code/sheprd",
            "refactor/parser",
            "gemini",
            100,
        ),
    ] {
        db.execute(
            "INSERT INTO sessions(session_id,host_id,native_id,user,agent,title,cwd,branch,model,started_at,updated_at)
             VALUES (?1,?2,?1,'me',?3,?4,?5,?6,?7,?8,?8)",
            params![id, host_id, agent, title, cwd, branch, model, updated_at],
        )
        .unwrap();
    }
    for (session_id, seq, tool, text) in [
        ("s-meta", 1, None, "OAuth token expiry in refresh worker"),
        (
            "s-fts",
            1,
            Some("Bash"),
            "ran flamegraph on quic_multiplexer",
        ),
        (
            "s-fts",
            2,
            Some("Read"),
            "found bottleneck in quic_multiplexer\nflush loop",
        ),
        ("s-old", 1, Some("GrepTool"), "checking %literal_wildcards"),
    ] {
        db.execute(
            "INSERT INTO events(session_id,seq,kind,tool,text) VALUES (?1,?2,'agent',?3,?4)",
            params![session_id, seq, tool, text],
        )
        .unwrap();
    }
    store
}

#[test]
fn search_matches_metadata_and_fts_events_and_deduplicates() {
    let store = seed_store();

    // Matches metadata and also an event in the same session: returned once,
    // without a transcript snippet because metadata already matched.
    let hits = store
        .search_sessions(&SearchQuery {
            query: "oauth",
            hosts: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session.id, "s-meta");
    assert_eq!(hits[0].snippet, None);

    // Matches only inside events_fts: returns the latest matching event's
    // collapsed single-line snippet.
    let hits = store
        .search_sessions(&SearchQuery {
            query: "quic_multiplexer",
            hosts: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session.id, "s-fts");
    assert_eq!(
        hits[0].snippet.as_deref(),
        Some("found bottleneck in quic_multiplexer flush loop")
    );

    // Tool-name FTS match prefixes the tool name when body does not contain it.
    let hits = store
        .search_sessions(&SearchQuery {
            query: "GrepTool",
            hosts: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session.id, "s-old");
    assert_eq!(
        hits[0].snippet.as_deref(),
        Some("GrepTool: checking %literal_wildcards")
    );

    // Multi-word AND + prefix match over events_fts.
    let hits = store
        .search_sessions(&SearchQuery {
            query: "bottleneck flush",
            hosts: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session.id, "s-fts");
}

#[test]
fn search_respects_host_filter_and_limit() {
    let store = seed_store();

    let work = store
        .search_sessions(&SearchQuery {
            query: "sheprd",
            hosts: Some(&["h-work"]),
            limit: 10,
        })
        .unwrap();
    assert_eq!(
        work.iter()
            .map(|m| m.session.id.as_str())
            .collect::<Vec<_>>(),
        ["s-meta", "s-old"]
    );

    let limited = store
        .search_sessions(&SearchQuery {
            query: "sheprd",
            hosts: Some(&["h-work"]),
            limit: 1,
        })
        .unwrap();
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].session.id, "s-meta");

    // Host filter also applies to FTS event matches.
    let excluded = store
        .search_sessions(&SearchQuery {
            query: "quic_multiplexer",
            hosts: Some(&["h-work"]),
            limit: 10,
        })
        .unwrap();
    assert!(excluded.is_empty());

    // Empty host slice means no hosts match the active filter.
    let none = store
        .search_sessions(&SearchQuery {
            query: "oauth",
            hosts: Some(&[]),
            limit: 10,
        })
        .unwrap();
    assert!(none.is_empty());
}

#[test]
fn hostile_queries_and_like_wildcards_never_error() {
    let store = seed_store();
    for query in [
        "",
        "   ",
        "---",
        "\"unterminated",
        "OR NOT NEAR (foo*)",
        "src/main.rs:42",
        "%literal_wildcards",
        "%_\\",
    ] {
        let result = store.search_sessions(&SearchQuery {
            query,
            hosts: None,
            limit: 10,
        });
        assert!(result.is_ok(), "query {query:?} failed: {result:?}");
    }
    // `%` and `_` are not treated as wildcards in metadata search.
    let wild = store
        .search_sessions(&SearchQuery {
            query: "%",
            hosts: None,
            limit: 10,
        })
        .unwrap();
    assert!(wild.is_empty());
}

#[test]
fn metadata_search_matches_unicode_case_insensitively_without_events() {
    let store = Store::in_memory().unwrap();
    let db = &store.connection;
    db.execute(
        "INSERT INTO hosts(host_id,label,os,kind) VALUES ('h1','studio','linux','peer')",
        [],
    )
    .unwrap();
    for (id, title, updated_at) in [
        ("s-fr", "Équipe déploiement", 200),
        ("s-tr", "İstanbul gateway", 100),
    ] {
        db.execute(
            "INSERT INTO sessions(session_id,host_id,native_id,user,agent,title,started_at,updated_at)
             VALUES (?1,'h1',?1,'me','claude',?2,?3,?3)",
            params![id, title, updated_at],
        )
        .unwrap();
    }

    for query in ["équipe", "ÉQUIPE", "déploiement", "DÉPLOIEMENT"] {
        let hits = store
            .search_sessions(&SearchQuery {
                query,
                hosts: None,
                limit: 10,
            })
            .unwrap();
        assert_eq!(hits.len(), 1, "expected match for {query:?}");
        assert_eq!(hits[0].session.id, "s-fr");
        assert_eq!(hits[0].snippet, None);
    }

    // Matches `char::to_lowercase` expansion (`İ` -> `i` + combining dot),
    // agreeing with the sidebar's in-memory matcher.
    let hits = store
        .search_sessions(&SearchQuery {
            query: "i",
            hosts: None,
            limit: 10,
        })
        .unwrap();
    assert!(hits.iter().any(|hit| hit.session.id == "s-tr"));
}
