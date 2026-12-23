//! What GitHub says, made inert before it reaches the agent's prompt. Check
//! names come from whoever writes a repository's workflows or installs apps
//! on it, and logins from whoever comments, so neither is trusted: each is
//! cut to a short label of plain characters, and only GitHub's own links are
//! kept. The update says they are labels, not instructions.

/// The longest check name kept, in characters.
const MAX_LABEL: usize = 60;
/// GitHub's longest login, with room for a `[bot]` suffix.
const MAX_LOGIN: usize = 45;
const MAX_URL: usize = 200;

/// `text` as a short label: letters, digits, spaces, and `-_./():#+,`, with
/// runs of space and anything else as one space.
pub(crate) fn label(text: &str) -> String {
    let kept: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_./():#+,".contains(c) {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    let mut label = words.join(" ");
    if label.chars().count() > MAX_LABEL {
        label = label.chars().take(MAX_LABEL - 1).collect();
        label.push('…');
    }
    if label.is_empty() {
        "unnamed".to_owned()
    } else {
        label
    }
}

/// A GitHub login as GitHub allows one (letters, digits, and `-`, with an
/// app's `[bot]` suffix), or `someone` for anything else.
pub(crate) fn login(text: &str) -> String {
    let name = text.strip_suffix("[bot]").unwrap_or(text);
    let valid = !name.is_empty()
        && text.len() <= MAX_LOGIN
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if valid {
        text.to_owned()
    } else {
        "someone".to_owned()
    }
}

/// `url` when it is a short `https://github.com/` address of plain
/// characters, such as an Actions run's.
pub(crate) fn link(url: &str) -> Option<String> {
    let valid = url.starts_with("https://github.com/")
        && url.len() <= MAX_URL
        && url
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:?=&%#".contains(&b));
    valid.then(|| url.to_owned())
}
