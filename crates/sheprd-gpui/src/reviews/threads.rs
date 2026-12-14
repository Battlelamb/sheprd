//! GitHub's thread state can change without a new Greptile review or a push.
//! Read it alongside the hosted service, never during rendering.
use serde::Deserialize;
use serde_json::json;
use sheprd_github::{Server, Tokens};
use sheprd_review::{
    ChatInsights, Finding, FindingStatus, PullRequestTarget, model::title_from_body,
};
use std::time::Duration;

// i18n: data
const QUERY: &str = r#"query($owner:String!, $repo:String!, $number:Int!) {
  repository(owner:$owner, name:$repo) {
    pullRequest(number:$number) {
      reviewThreads(first:100) {
        pageInfo { hasNextPage }
        nodes {
          isResolved path line startLine originalLine originalStartLine
          comments(first:1) { nodes { author { __typename login } url body } }
        }
      }
    }
  }
}"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Threads {
    page_info: PageInfo,
    nodes: Vec<Thread>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    is_resolved: bool,
    path: String,
    line: Option<u32>,
    start_line: Option<u32>,
    original_line: Option<u32>,
    original_start_line: Option<u32>,
    comments: Comments,
}

#[derive(Deserialize)]
struct Comments {
    nodes: Vec<Comment>,
}

#[derive(Deserialize)]
struct Comment {
    author: Option<Author>,
    url: String,
    body: String,
}

#[derive(Deserialize)]
struct Author {
    #[serde(rename = "__typename")]
    kind: String,
    login: String,
}

fn read(tokens: &Tokens, target: &PullRequestTarget) -> Option<Threads> {
    let (owner, repo) = target.repository.split_once('/')?;
    let token = tokens.for_owner(&Server::GitHub, owner)?;
    let mut response = sheprd_github::graphql(
        "chat_reviews",
        token,
        QUERY,
        json!({"owner":owner, "repo":repo, "number":target.pr_number}),
        Duration::from_secs(10),
        || false,
        &mut None,
    )
    .inspect_err(|error| tracing::debug!(category="reviews", %error, "Thread lookup failed"))
    .ok()?;
    serde_json::from_value(response["data"]["repository"]["pullRequest"]["reviewThreads"].take())
        .ok()
}

impl Thread {
    fn matches(&self, finding: &Finding) -> bool {
        let Some(comment) = self.comments.nodes.first() else {
            return false;
        };
        if !comment
            .author
            .as_ref()
            // i18n: data
            .is_some_and(|a| a.kind == "Bot" && a.login == "greptile-apps")
        {
            return false;
        }
        if let Some(url) = &finding.url
            && url.contains("#discussion_r")
        {
            return url == &comment.url;
        }
        if comment
            .url
            .split_once("#discussion_r")
            .is_some_and(|(_, id)| id == finding.id)
        {
            return true;
        }
        if finding.file_path.as_ref() != Some(&self.path) {
            return false;
        }
        let matches_range = |start: Option<u32>, end: Option<u32>| {
            end.is_some()
                && finding.line_start == start.or(end)
                && finding.line_end.is_none_or(|line| Some(line) == end)
        };
        (matches_range(self.original_start_line, self.original_line)
            || matches_range(self.start_line, self.line))
            && finding.title == title_from_body(&comment.body)
    }
}

fn belongs(f: &Finding, target: &PullRequestTarget) -> bool {
    !f.is_security()
        && f.pr_number == Some(target.pr_number)
        && f.repository
            .as_ref()
            .is_some_and(|repo| repo.eq_ignore_ascii_case(&target.repository))
}

pub(super) fn reconcile(
    insights: &mut ChatInsights,
    targets: &[PullRequestTarget],
    tokens: Option<&Tokens>,
) {
    let mut rows = std::mem::take(&mut insights.review_findings);
    rows.append(&mut insights.resolved_findings);
    for target in targets {
        if !rows.iter().any(|f| belongs(f, target)) {
            continue;
        }
        let Some(threads) = tokens.and_then(|tokens| read(tokens, target)) else {
            insights.incomplete = true;
            continue;
        };
        if threads.page_info.has_next_page {
            // A second match beyond the first page could make a range ambiguous.
            insights.incomplete = true;
            continue;
        }
        apply(&mut rows, target, &threads.nodes);
    }
    rows.append(&mut insights.security_findings);
    insights.set_findings(rows);
}

fn apply(rows: &mut Vec<Finding>, target: &PullRequestTarget, threads: &[Thread]) {
    let mut seen = std::collections::HashSet::new();
    rows.retain_mut(|row| {
        if !belongs(row, target) {
            return true;
        }
        let mut matches = threads.iter().filter(|t| t.matches(row));
        if let Some(thread) = matches.next()
            && matches.next().is_none()
        {
            row.status = if thread.is_resolved {
                FindingStatus::Addressed
            } else {
                FindingStatus::Open
            };
            if let Some(comment) = thread.comments.nodes.first() {
                row.url = Some(comment.url.clone());
                return seen.insert(&comment.url);
            }
        }
        true
    });
}

#[cfg(test)]
mod tests;
