//! One PR including its terminal state. Absence from an open list is never
//! evidence of merge. Only IDs and structured status fields reach the watcher.
use super::super::Error;
use super::*;
use sheprd_automation::Watch;

const QUERY: &str = concat!(
    r#"query($owner: String!, $repo: String!, $number: Int!) {
    viewer { login }
    repository(owner: $owner, name: $repo) {
      pullRequest(number: $number) {
        state
        reviews(last: 100) { nodes { id state author { login } commit { oid } } }
"#,
    pr_state_fields!(),
    "}}}"
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Life {
    Open,
    Closed,
    Merged,
}

#[derive(Debug)]
pub(crate) struct Observation {
    pub life: Life,
    pub head: String,
    pub viewer: String,
    pub failed: bool,
    pub passed: bool,
    pub conflict: Option<bool>,
    pub reviews: Vec<String>,
}

fn parse(data: &Value, watch: &Watch, branch: &str) -> Option<Observation> {
    let viewer = data.pointer("/data/viewer/login")?.as_str()?;
    let node = data.pointer("/data/repository/pullRequest")?;
    let pr = parse_pr_node(node)?;
    if !pr.is_same_repository()
        || pr.number != watch.number
        || pr.head_branch != branch
        || !pr.url.eq_ignore_ascii_case(&format!(
            "https://github.com/{}/pull/{}",
            watch.slug, watch.number
        ))
        || pr.head_sha.len() != 40
        || !pr.head_sha.bytes().all(|b| b.is_ascii_hexdigit())
        || viewer.is_empty()
    {
        return None;
    }
    let life = match node.get("state")?.as_str()? {
        "OPEN" => Life::Open,
        "CLOSED" => Life::Closed,
        "MERGED" => Life::Merged,
        _ => return None,
    };
    let mut reviews = Vec::new();
    for row in node.pointer("/reviews/nodes")?.as_array()? {
        if matches!(
            row.get("state")?.as_str()?,
            "APPROVED" | "COMMENTED" | "CHANGES_REQUESTED"
        ) && row
            .pointer("/author/login")
            .and_then(Value::as_str)
            .is_some_and(|author| !author.eq_ignore_ascii_case(viewer))
            && row.pointer("/commit/oid")?.as_str()? == pr.head_sha
        {
            reviews.push(row.get("id")?.as_str()?.to_owned());
        }
    }
    let conflict = match pr.merge_state.as_deref() {
        None | Some("UNKNOWN") => None,
        _ => Some(happened(&pr, PrEvent::Conflicts)),
    };
    Some(Observation {
        life,
        viewer: viewer.into(),
        failed: happened(&pr, PrEvent::CheckFailed),
        passed: happened(&pr, PrEvent::CiPassed),
        conflict,
        reviews,
        head: pr.head_sha,
    })
}

pub(crate) fn read(
    repo: &Path,
    gh: Option<&Path>,
    watch: &Watch,
    branch: &str,
    until: Until<'_>,
) -> Result<Option<Observation>> {
    let (owner, name) = repo_slug(repo)?;
    if !watch.slug.eq_ignore_ascii_case(&format!("{owner}/{name}")) {
        return Ok(None);
    }
    let mut data = graphql(
        repo,
        gh,
        QUERY,
        &owner,
        &name,
        &[("number", &watch.number.to_string())],
        until,
    )?;
    let node = data
        .pointer_mut("/data/repository/pullRequest")
        .filter(|n| n.is_object())
        .ok_or_else(|| Error::Command {
            command: "read linked PR".into(),
            message: "missing pull request".into(),
        })?;
    read_all_checks(repo, gh, (&owner, &name), node, until)?;
    Ok(parse(&data, watch, branch))
}

#[test]
fn bound_only_current_reviews_from_others_on_the_expected_repository() {
    use serde_json::json;
    let w = Watch {
        slug: "lumen/app".into(),
        number: 482,
        checks: true,
        reviews: true,
        conflicts: true,
        merged: true,
    };
    let sha = "a".repeat(40);
    let mut data = json!({"data":{"viewer":{"login":"me"},"repository":{"pullRequest":{
        "number":482,"state":"OPEN","title":"title","url":"https://github.com/lumen/app/pull/482",
        "headRefName":"fix","headRefOid":sha,"isCrossRepository":false,
        "headRepositoryOwner":{"login":"lumen"},"baseRepository":{"owner":{"login":"lumen"}},
        "reviews":{"nodes":[
            {"id":"one","state":"COMMENTED","author":{"login":"me"},"commit":{"oid":sha}},
            {"id":"two","state":"APPROVED","author":{"login":"you"},"commit":{"oid":"old"}},
            {"id":"three","state":"CHANGES_REQUESTED","author":{"login":"you"},"commit":{"oid":sha}}
        ]}
    }}}});
    assert_eq!(
        parse(&data, &w, "fix").map(|o| o.reviews),
        Some(vec!["three".to_owned()])
    );
    assert!(parse(&data, &w, "wrong").is_none());
    data["data"]["repository"]["pullRequest"]["isCrossRepository"] = json!(true);
    assert!(parse(&data, &w, "fix").is_none());
}
