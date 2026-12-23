//! Asking GitHub where a watched pull request stands, with the `gh` the
//! agent itself uses in the chat's folder: a small GraphQL query per look,
//! with bounded output and a deadline, so a slow answer never holds anything
//! up and nothing waits on a prompt.

// Tests answer for GitHub (`super::Watches::new`).
#![cfg_attr(test, allow(dead_code))]

use std::{
    io::Read,
    path::Path,
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;
use sheprd_chat_protocol::PullRequest;

use super::{
    inert,
    track::{Check, Counted, Outcome, Snapshot, State, Thread},
};

/// The longest one look may take.
const DEADLINE: Duration = Duration::from_secs(30);
/// The most a look reads of `gh`'s answer, or of its error.
const MAX_OUTPUT: u64 = 1024 * 1024;
const MAX_ERROR: u64 = 4 * 1024;
const POLL: Duration = Duration::from_millis(50);

/// The most pages of checks a look reads, 100 each.
const MAX_PAGES: usize = 5;

const QUERY: &str = r#"query($owner: String!, $name: String!, $number: Int!, $after: String) {
  viewer { login }
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      state headRefOid mergeable reviewDecision
      comments(last: 20) { totalCount nodes { author { __typename login } } }
      reviews(last: 20) { totalCount nodes { author { __typename login } state } }
      reviewThreads(last: 50) { nodes { id comments(last: 1) { totalCount nodes { author { login } } } } }
      commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 100, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes {
          __typename
          ... on CheckRun { databaseId status conclusion detailsUrl }
          ... on StatusContext { context state targetUrl }
        }
      } } } } }
    }
  }
}"#;

/// Where `pull` stands, asked with `gh` in `cwd`: one query, and one more
/// for each further hundred checks.
pub(crate) fn fetch(pull: &PullRequest, cwd: &Path) -> Result<Snapshot, String> {
    let mut first: Option<Value> = None;
    let mut more = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let page = ask(pull, cwd, after.as_deref())?;
        let info = contexts(&page).and_then(|contexts| contexts.get("pageInfo"));
        let next = info
            .filter(|info| info.get("hasNextPage").and_then(Value::as_bool) == Some(true))
            .and_then(|info| info.get("endCursor"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        match &first {
            None => first = Some(page),
            Some(_) => more.extend(nodes(&page).cloned()),
        }
        after = next;
        if after.is_none() {
            break;
        }
    }
    let first = first.ok_or_else(|| "GitHub gave no answer".to_owned())?;
    let mut snapshot = parse(&first, &pull.repo)
        .ok_or_else(|| "GitHub does not show that pull request".to_owned())?;
    snapshot
        .checks
        .extend(more.iter().filter_map(|node| check(node, &pull.repo)));
    snapshot.complete = after.is_none();
    Ok(snapshot)
}

/// One page of the answer, from the checks after `after`.
fn ask(pull: &PullRequest, cwd: &Path, after: Option<&str>) -> Result<Value, String> {
    let (owner, name) = pull
        .repo
        .split_once('/')
        .ok_or_else(|| "not a GitHub repository".to_owned())?;
    let mut command = sheprd_client::new_command("gh");
    command
        .args(["api", "graphql", "-f"])
        .arg(format!("query={QUERY}"))
        .arg("-f")
        .arg(format!("owner={owner}"))
        .arg("-f")
        .arg(format!("name={name}"))
        .arg("-F")
        .arg(format!("number={}", pull.number));
    if let Some(after) = after {
        command.arg("-f").arg(format!("after={after}"));
    }
    let mut child = command
        .current_dir(cwd)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run gh: {error}"))?;
    let stdout = child.stdout.take().map(|out| read(out, MAX_OUTPUT));
    let stderr = child.stderr.take().map(|err| read(err, MAX_ERROR));
    let deadline = Instant::now() + DEADLINE;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("GitHub took too long to answer".to_owned());
            }
            Err(error) => return Err(format!("gh: {error}")),
        }
    };
    let output = stdout.and_then(|out| out.join().ok()).unwrap_or_default();
    if !status.success() {
        let error = stderr.and_then(|err| err.join().ok()).unwrap_or_default();
        let error = String::from_utf8_lossy(&error);
        let error = error.lines().find(|line| !line.trim().is_empty());
        return Err(sheprd_chat_protocol::excerpt::one_line(
            error.unwrap_or("gh failed"),
            200,
        ));
    }
    serde_json::from_slice(&output).map_err(|_| "GitHub's answer is not JSON".to_owned())
}

fn contexts(page: &Value) -> Option<&Value> {
    page.pointer("/data/repository/pullRequest/commits/nodes/0/commit/statusCheckRollup/contexts")
}

fn nodes(page: &Value) -> impl Iterator<Item = &Value> {
    contexts(page)
        .and_then(|contexts| contexts.get("nodes"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// Reads at most `limit` bytes of `from` on a thread of its own, so a full
/// pipe never blocks `gh`.
fn read(from: impl Read + Send + 'static, limit: u64) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut from = from;
        let _ = from.by_ref().take(limit).read_to_end(&mut bytes);
        // Whatever is past the limit is drained, so `gh` can exit.
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        bytes
    })
}

/// The snapshot the first page of an answer describes, for `repo`
/// (`OWNER/REPO`), whose own run links alone are kept. Who wrote a review or
/// comment is told only as a person or a bot, never by name.
pub(crate) fn parse(value: &Value, repo: &str) -> Option<Snapshot> {
    let data = value.get("data")?;
    let viewer = data.pointer("/viewer/login").and_then(Value::as_str);
    let pull = data.pointer("/repository/pullRequest")?;
    if pull.is_null() {
        return None;
    }
    let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let state = match pull.get("state").and_then(Value::as_str)? {
        "MERGED" => State::Merged,
        "CLOSED" => State::Closed,
        _ => State::Open,
    };
    let theirs = |node: &Value| {
        let login = node.pointer("/author/login").and_then(Value::as_str);
        // A deleted account shows as no author: still someone else.
        login.is_none() || login != viewer
    };
    let bot =
        |node: &Value| node.pointer("/author/__typename").and_then(Value::as_str) == Some("Bot");
    let comments = counted(pull.get("comments"), |node| {
        theirs(node).then_some(if bot(node) { "a bot" } else { "a person" })
    });
    let reviews = counted(pull.get("reviews"), |node| {
        if !theirs(node) {
            return None;
        }
        let state = node.get("state").and_then(Value::as_str);
        Some(match (bot(node), state) {
            (false, Some("APPROVED")) => "a person (approved)",
            (false, Some("CHANGES_REQUESTED")) => "a person (changes requested)",
            (false, _) => "a person",
            (true, Some("APPROVED")) => "a bot (approved)",
            (true, Some("CHANGES_REQUESTED")) => "a bot (changes requested)",
            (true, _) => "a bot",
        })
    });
    let threads = pull
        .pointer("/reviewThreads/nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|node| {
            let comments = node.get("comments")?;
            let last = comments.pointer("/nodes/0")?;
            Some(Thread {
                id: text(node, "id")?,
                comments: comments.get("totalCount").and_then(Value::as_u64)?,
                last_by_other: theirs(last),
            })
        })
        .collect();
    let checks = nodes(value).filter_map(|node| check(node, repo)).collect();
    Some(Snapshot {
        state,
        head: text(pull, "headRefOid").unwrap_or_default(),
        conflicting: pull.get("mergeable").and_then(Value::as_str) == Some("CONFLICTING"),
        decision: text(pull, "reviewDecision"),
        reviews,
        comments,
        threads,
        checks,
        complete: true,
    })
}

fn counted(connection: Option<&Value>, who: impl Fn(&Value) -> Option<&'static str>) -> Counted {
    let Some(connection) = connection else {
        return Counted::default();
    };
    Counted {
        total: connection
            .get("totalCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        latest: connection
            .get("nodes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(who)
            .collect(),
    }
}

/// How a check that ended without passing failed, in a fixed word.
fn failed(conclusion: &str) -> &'static str {
    match conclusion {
        "TIMED_OUT" => "timed out",
        "CANCELLED" => "was cancelled",
        "ACTION_REQUIRED" => "needs action",
        "STARTUP_FAILURE" => "failed to start",
        "STALE" => "went stale",
        "ERROR" => "errored",
        _ => "failed",
    }
}

fn check(node: &Value, repo: &str) -> Option<Check> {
    let text = |key: &str| node.get(key).and_then(Value::as_str);
    let url = |key: &str| text(key).and_then(|url| inert::link(url, repo));
    match text("__typename")? {
        "CheckRun" => {
            let outcome = if text("status") != Some("COMPLETED") {
                Outcome::Pending
            } else {
                match text("conclusion") {
                    Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => Outcome::Passed,
                    Some(other) => Outcome::Failed(failed(other)),
                    None => Outcome::Pending,
                }
            };
            Some(Check {
                id: format!("run:{}", node.get("databaseId").and_then(Value::as_u64)?),
                outcome,
                url: url("detailsUrl"),
            })
        }
        "StatusContext" => Some(Check {
            id: format!("status:{}", text("context")?),
            outcome: match text("state")? {
                "SUCCESS" => Outcome::Passed,
                "PENDING" | "EXPECTED" => Outcome::Pending,
                other => Outcome::Failed(failed(other)),
            },
            url: url("targetUrl"),
        }),
        _ => None,
    }
}
