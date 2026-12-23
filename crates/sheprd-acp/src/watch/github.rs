//! Asking GitHub where a watched pull request stands, with the `gh` the
//! agent itself uses in the chat's folder: one small GraphQL query per look,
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
    track::{Check, Counted, Outcome, Snapshot, State},
};

/// The longest one look may take.
const DEADLINE: Duration = Duration::from_secs(30);
/// The most a look reads of `gh`'s answer, or of its error.
const MAX_OUTPUT: u64 = 1024 * 1024;
const MAX_ERROR: u64 = 4 * 1024;
const POLL: Duration = Duration::from_millis(50);

const QUERY: &str = r#"query($owner: String!, $name: String!, $number: Int!) {
  viewer { login }
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      state headRefOid mergeable reviewDecision
      comments(last: 20) { totalCount nodes { author { login } } }
      reviews(last: 20) { totalCount nodes { author { login } state } }
      commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 100) { nodes {
        __typename
        ... on CheckRun { name status conclusion detailsUrl checkSuite { workflowRun { workflow { name } } } }
        ... on StatusContext { context state targetUrl }
      } } } } } }
    }
  }
}"#;

/// Where `pull` stands, asked with `gh` in `cwd`.
pub(crate) fn fetch(pull: &PullRequest, cwd: &Path) -> Result<Snapshot, String> {
    let (owner, name) = pull
        .repo
        .split_once('/')
        .ok_or_else(|| "not a GitHub repository".to_owned())?;
    let mut child = sheprd_client::new_command("gh")
        .args(["api", "graphql", "-f"])
        .arg(format!("query={QUERY}"))
        .arg("-f")
        .arg(format!("owner={owner}"))
        .arg("-f")
        .arg(format!("name={name}"))
        .arg("-F")
        .arg(format!("number={}", pull.number))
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
    let value: Value =
        serde_json::from_slice(&output).map_err(|_| "GitHub's answer is not JSON".to_owned())?;
    parse(&value).ok_or_else(|| "GitHub does not show that pull request".to_owned())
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

/// The snapshot a GraphQL answer describes.
pub(crate) fn parse(value: &Value) -> Option<Snapshot> {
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
    let author = |node: &Value| {
        let login = node.pointer("/author/login").and_then(Value::as_str);
        // A deleted account shows as no author: still someone else.
        (login.is_none() || login != viewer).then(|| inert::login(login.unwrap_or("ghost")))
    };
    let comments = counted(pull.get("comments"), |node| author(node));
    let reviews = counted(pull.get("reviews"), |node| {
        let who = author(node)?;
        let how = match node.get("state").and_then(Value::as_str) {
            Some("APPROVED") => "approved",
            Some("CHANGES_REQUESTED") => "changes requested",
            Some("COMMENTED") => "commented",
            Some("DISMISSED") => "dismissed",
            _ => return Some(who),
        };
        Some(format!("{who} ({how})"))
    });
    let contexts = pull
        .pointer("/commits/nodes/0/commit/statusCheckRollup/contexts/nodes")
        .and_then(Value::as_array);
    let checks = contexts.into_iter().flatten().filter_map(check).collect();
    Some(Snapshot {
        state,
        head: text(pull, "headRefOid").unwrap_or_default(),
        conflicting: pull.get("mergeable").and_then(Value::as_str) == Some("CONFLICTING"),
        decision: text(pull, "reviewDecision"),
        reviews,
        comments,
        checks,
    })
}

fn counted(connection: Option<&Value>, who: impl Fn(&Value) -> Option<String>) -> Counted {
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

fn check(node: &Value) -> Option<Check> {
    let text = |key: &str| node.get(key).and_then(Value::as_str);
    match text("__typename")? {
        "CheckRun" => {
            let name = text("name")?;
            let workflow = node
                .pointer("/checkSuite/workflowRun/workflow/name")
                .and_then(Value::as_str);
            let outcome = if text("status") != Some("COMPLETED") {
                Outcome::Pending
            } else {
                match text("conclusion") {
                    Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => Outcome::Passed,
                    Some(other) => Outcome::Failed(inert::label(other)),
                    None => Outcome::Pending,
                }
            };
            Some(Check {
                name: inert::label(&match workflow {
                    Some(workflow) if !workflow.is_empty() => format!("{workflow} / {name}"),
                    _ => name.to_owned(),
                }),
                outcome,
                url: text("detailsUrl").and_then(inert::link),
            })
        }
        "StatusContext" => Some(Check {
            name: inert::label(text("context")?),
            outcome: match text("state")? {
                "SUCCESS" => Outcome::Passed,
                "PENDING" | "EXPECTED" => Outcome::Pending,
                other => Outcome::Failed(inert::label(other)),
            },
            url: text("targetUrl").and_then(inert::link),
        }),
        _ => None,
    }
}
