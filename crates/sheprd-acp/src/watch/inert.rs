//! The one piece of a GitHub answer the agent's update quotes: a link to a
//! check's log. A details link is set by whoever installed the check, and a
//! repository's name is words its owner picked, so only the watched
//! repository's own addresses are kept, and only when every part after it is
//! a number or one of the fixed words GitHub uses for runs, such as
//! `https://github.com/OWNER/REPO/actions/runs/1/job/2`.

/// The parts after the repository a kept link may have besides numbers.
const WORDS: [&str; 5] = ["actions", "runs", "job", "attempts", "checks"];
/// The most parts after the repository.
const MAX_PARTS: usize = 8;

/// `url` when it is a run of `repo` (`OWNER/REPO`) as GitHub links it.
pub(crate) fn link(url: &str, repo: &str) -> Option<String> {
    let path = url.strip_prefix("https://github.com/")?;
    // GitHub names a repository whatever case it is written in.
    let named = path.get(..repo.len())?;
    let rest = path.get(repo.len()..)?.strip_prefix('/')?;
    if !named.eq_ignore_ascii_case(repo) {
        return None;
    }
    let parts: Vec<&str> = rest.split('/').collect();
    let valid = parts.len() <= MAX_PARTS
        && parts.first().is_some_and(|first| WORDS.contains(first))
        && parts.iter().all(|part| {
            WORDS.contains(part)
                || (!part.is_empty()
                    && part.len() <= 20
                    && part.bytes().all(|b| b.is_ascii_digit()))
        });
    valid.then(|| url.to_owned())
}
