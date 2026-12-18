//! One script per host that reports what it has: its system, the tools it
//! installs with, herdr-core and `sheprd-acp`, each agent and whether it is
//! signed in, and the repositories the setup asks about. This computer is
//! read without a script (`local`).
//!
//! The report is one fact per line, its fields split by tabs, so a folder
//! with spaces stays whole; a line this version does not know is skipped.

use super::{plan::Repo, recipe};
use crate::cloud_setup::Agent;
use sheprd_client::shell_quote;

/// The longest report read back, which bounds a host's answer.
pub(super) const MAX_REPORT: usize = 64 * 1024;
/// At most this many folders are looked at on this computer.
pub(super) const MAX_ROOTS: usize = 256;
/// At most this many repositories are set up.
pub(super) const MAX_REPOS: usize = 64;

/// Where a repository stands on a host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RepoState {
    Missing,
    /// A checkout is there; `url` is its `origin`, if any.
    Present {
        url: Option<String>,
    },
    /// Something that is not a checkout holds the folder.
    Occupied,
}

/// What one host reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Survey {
    pub(crate) system: String,
    pub(crate) tools: recipe::Tools,
    pub(crate) core: bool,
    pub(crate) chats: bool,
    pub(crate) agents: Vec<Agent>,
    pub(crate) signed_in: Vec<Agent>,
    /// By index into the repositories asked about.
    pub(crate) repos: Vec<(usize, RepoState)>,
    /// The repositories behind the window's folders, on this computer.
    pub(crate) found: Vec<Repo>,
}

/// The script for a host: `repos` to look for under its home.
pub(crate) fn script(repos: &[Repo]) -> String {
    let mut script = String::from(
        // i18n: data
        r#"printf 'system\t%s %s\n' "$(uname -s)" "$(uname -m)"
for tool in mise npm curl git; do
  if command -v "$tool" >/dev/null 2>&1; then printf 'tool\t%s\n' "$tool"; fi
done
"#,
    );
    script.push_str(&format!(
        // i18n: data
        "if ( {candidates}\n  if [ -n \"$path\" ] && [ -x \"$path\" ]; then exit 0; fi\ndone; exit 1 ); then printf 'core\\n'; fi\n",
        candidates = sheprd_client::core_bridge::CANDIDATES,
    ));
    script.push_str(&format!(
        // i18n: data
        "{}\nif [ -n \"$daemon_acp\" ]; then printf 'chats\\n'; fi\n",
        crate::chat::remote_daemon_probe_script(),
    ));
    for agent in Agent::ALL {
        let program = recipe::program(*agent);
        script.push_str(&format!(
            // i18n: data
            "if command -v {program} >/dev/null 2>&1; then printf 'agent\\t{key}\\n'; fi\n\
             if {test}; then printf 'signed\\t{key}\\n'; fi\n",
            key = agent.key(),
            test = recipe::signed_in_test(*agent),
        ));
    }
    for (index, repo) in repos.iter().take(MAX_REPOS).enumerate() {
        script.push_str(&format!(
            // i18n: data
            r#"dir="$HOME"/{path}
if [ -d "$dir/.git" ] || [ -f "$dir/.git" ]; then printf 'repo\t{index}\tpresent\t%s\n' "$(git -C "$dir" remote get-url origin 2>/dev/null || :)"
elif [ -e "$dir" ]; then printf 'repo\t{index}\toccupied\n'
else printf 'repo\t{index}\tmissing\n'; fi
"#,
            path = shell_quote(&repo.path),
        ));
    }
    script
}

/// Reads a report; unknown or malformed lines are skipped.
pub(crate) fn parse(report: &str) -> Survey {
    let mut survey = Survey::default();
    for line in report.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["system", system] => survey.system = clean(system),
            ["tool", "mise"] => survey.tools.mise = true,
            ["tool", "npm"] => survey.tools.npm = true,
            ["tool", "curl"] => survey.tools.curl = true,
            ["tool", "git"] => survey.tools.git = true,
            ["core"] => survey.core = true,
            ["chats"] => survey.chats = true,
            ["agent", key] => push_agent(&mut survey.agents, key),
            ["signed", key] => push_agent(&mut survey.signed_in, key),
            ["repo", index, state, rest @ ..] => {
                let Ok(index) = index.parse::<usize>() else {
                    continue;
                };
                let state = match (*state, rest) {
                    ("missing", []) => RepoState::Missing,
                    ("occupied", []) => RepoState::Occupied,
                    ("present", [url]) => RepoState::Present {
                        url: (!url.is_empty()).then(|| clean(url)),
                    },
                    _ => continue,
                };
                if index < MAX_REPOS && !survey.repos.iter().any(|(known, _)| *known == index) {
                    survey.repos.push((index, state));
                }
            }
            _ => {}
        }
    }
    survey
}

fn push_agent(agents: &mut Vec<Agent>, key: &str) {
    if let Some(agent) = Agent::from_key(key)
        && !agents.contains(&agent)
    {
        agents.push(agent);
    }
}

/// A host's own text, without control characters, for display.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(512).collect()
}
