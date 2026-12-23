//! Who reviews a pull request and what each last decided. Read apart from
//! the pull request lookups, for the one a chat shows: GitHub may refuse a
//! requested team to some sign-ins, and that must not fail a lookup every
//! badge depends on.

use super::{API_TIMEOUT, AUTHOR_LIMIT, Target, avatar, bounded, text};
use crate::{
    ServerToken,
    pull_request::{self, node_id},
};
use serde_json::Value;

/// Reviewers kept, in the order they read.
const LIMIT: usize = 20;

const QUERY: &str = r#"query($owner: String!, $repo: String!, $number: Int!) {
  repository(owner: $owner, name: $repo) {
    pullRequest(number: $number) {
      id
      author { login }
      reviewRequests(first: 20) { nodes { requestedReviewer {
        __typename
        ... on User { id login name avatarUrl(size: 64) }
        ... on Bot { login avatarUrl(size: 64) }
      } } }
      latestOpinionatedReviews(first: 20) { nodes { state author { __typename login avatarUrl(size: 64) ... on User { id name } } } }
      latestReviews(first: 20) { nodes { state author { __typename login avatarUrl(size: 64) ... on User { id name } } } }
      reviewThreads(first: 100) { nodes { isResolved comments(first: 1) { nodes { author { __typename login avatarUrl(size: 64) ... on User { id name } } } } } }
    }
  }
}"#;

pub(super) const REQUEST_MUTATION: &str = r#"mutation($id: ID!, $user: ID!) {
  requestReviews(input: {pullRequestId: $id, userIds: [$user], union: true}) { pullRequest { id } }
}"#;

/// Where one reviewer stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approved,
    ChangesRequested,
    /// Left comments without approving or requesting changes.
    Commented,
    /// Asked, and has not answered since.
    Waiting,
}

/// One reviewer, display-ready and bounded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reviewer {
    /// A person's node ID, which asks them for another review. Apps have none.
    pub id: Option<String>,
    pub login: String,
    /// The name they go by, or their login.
    pub name: String,
    /// Their GitHub avatar, only ever on GitHub's avatar host.
    pub avatar: Option<String>,
    /// Whether this is an app rather than a person.
    pub bot: bool,
    /// Conversations they started that are not resolved, of the first 100.
    pub unresolved: usize,
    pub verdict: Verdict,
}

/// Reads who reviews `target`. Blocking.
pub fn read(target: &Target, token: &ServerToken) -> crate::Result<Vec<Reviewer>> {
    let response = crate::graphql(
        "pr_reviewers",
        token,
        QUERY,
        serde_json::json!({"owner": target.owner, "repo": target.repo, "number": target.number}),
        API_TIMEOUT,
        || false,
        &mut None,
    )?;
    parse(&response, &target.id)
}

/// The reviewers in `response`. One asked again waits, whatever they said
/// before; else an approval or a request for changes outlasts later comments.
/// Whoever started an unresolved conversation counts too, even once their
/// review was dismissed. The author's own replies, which GitHub also counts
/// as reviews, do not.
pub(super) fn parse(response: &Value, id: &str) -> crate::Result<Vec<Reviewer>> {
    let pr = &response["data"]["repository"]["pullRequest"];
    if pr["id"].as_str() != Some(id) {
        return Err(pull_request::Error::Identity.into());
    }
    let nodes = |field: &str| pr[field]["nodes"].as_array().into_iter().flatten();
    let requested = nodes("reviewRequests")
        .filter_map(|node| reviewer(&node["requestedReviewer"], Verdict::Waiting));
    let reviewed = nodes("latestOpinionatedReviews")
        .chain(nodes("latestReviews"))
        .filter_map(|node| {
            let verdict = match node["state"].as_str()? {
                "APPROVED" => Verdict::Approved,
                "CHANGES_REQUESTED" => Verdict::ChangesRequested,
                "COMMENTED" => Verdict::Commented,
                _ => return None,
            };
            reviewer(&node["author"], verdict)
        });
    let unresolved: Vec<&Value> = nodes("reviewThreads")
        .filter(|thread| thread["isResolved"] == false)
        .map(|thread| &thread["comments"]["nodes"][0]["author"])
        .collect();
    let commented = unresolved
        .iter()
        .filter_map(|author| reviewer(author, Verdict::Commented));
    let author = text(&pr["author"]["login"]);
    let mut found: Vec<Reviewer> = Vec::new();
    for next in requested.chain(reviewed).chain(commented) {
        let known = found
            .iter()
            .any(|reviewer| reviewer.login.eq_ignore_ascii_case(&next.login));
        if found.len() < LIMIT && !known && !next.login.eq_ignore_ascii_case(&author) {
            found.push(next);
        }
    }
    for reviewer in &mut found {
        reviewer.unresolved = unresolved
            .iter()
            .filter(|author| text(&author["login"]).eq_ignore_ascii_case(&reviewer.login))
            .count();
    }
    Ok(found)
}

/// The person or app `node` describes. A team, or an account GitHub no
/// longer has, names nobody.
fn reviewer(node: &Value, verdict: Verdict) -> Option<Reviewer> {
    let login = bounded(&text(&node["login"]), AUTHOR_LIMIT);
    if login.is_empty() {
        return None;
    }
    let name = bounded(&text(&node["name"]), AUTHOR_LIMIT);
    Some(Reviewer {
        id: node["id"]
            .as_str()
            .filter(|id| node["__typename"] == "User" && node_id(id))
            .map(str::to_owned),
        name: if name.is_empty() { login.clone() } else { name },
        login,
        avatar: avatar(node),
        bot: node["__typename"] == "Bot",
        unresolved: 0,
        verdict,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
