//! Which entry answers an agent's `:::secret` request, and how an entry's
//! scope and sync mode read in Settings. Pure: no disk, no keys.

use sheprd_credentials::vault::{Entry, Scope, SyncMode};

/// The entry that may answer a request for `key` on `computer`, in a
/// worktree whose origin is `repository` when known. Sheprd's own
/// sign-ins are never offered to an agent.
pub(crate) fn find_match<'a>(
    entries: &'a [Entry],
    key: &str,
    computer: &str,
    repository: Option<&str>,
) -> Option<&'a Entry> {
    entries.iter().find(|entry| {
        entry.name == key
            && entry.is_agent_offer_allowed()
            && scope_allows(&entry.scope, computer, repository)
    })
}

/// Whether `scope` lets `computer` receive the entry in `repository`. An
/// empty scope asks every time, anywhere; the person's click is the ask.
pub(crate) fn scope_allows(scope: &Scope, computer: &str, repository: Option<&str>) -> bool {
    if is_open(scope) {
        return true;
    }
    if !scope.covers(computer) {
        return false;
    }
    scope.repositories.is_empty()
        || repository
            .and_then(normalize_repository)
            .is_some_and(|want| {
                scope
                    .repositories
                    .iter()
                    .any(|allowed| normalize_repository(allowed).as_ref() == Some(&want))
            })
}

fn is_open(scope: &Scope) -> bool {
    !scope.any_computer && scope.computers.is_empty() && scope.repositories.is_empty()
}

/// A Git remote as `https://host/owner/repo`, lowercase, the form scopes
/// keep: from `git@host:owner/repo.git`, `ssh://git@host:22/owner/repo`,
/// or `https://user@host/owner/repo.git`. `None` when it names no path.
pub(crate) fn normalize_repository(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let rest = match raw.split_once("://") {
        Some((_, rest)) => rest.to_owned(),
        // scp-like `user@host:path`, or bare `host/owner/repo`.
        None => match raw.split_once(':') {
            Some((host, path)) => format!("{host}/{path}"),
            None if raw.contains('/') && !raw.chars().any(char::is_whitespace) => raw.to_owned(),
            None => return None,
        },
    };
    let rest = rest
        .rsplit_once('@')
        .map_or(rest.as_str(), |(_, after)| after);
    let (host, path) = rest.split_once('/')?;
    let host = host.split(':').next().unwrap_or(host);
    let path = path
        .split(['?', '#'])
        .next()
        .unwrap_or(path)
        .trim_matches('/')
        .trim_end_matches(".git");
    if host.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("https://{host}/{path}").to_ascii_lowercase())
}

/// The three scopes the desktop form offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ScopeChoice {
    /// Any computer may receive it.
    AnyComputer,
    /// This computer alone: the only scope a desktop writes by default.
    #[default]
    ThisComputer,
    /// This computer, in the repositories listed.
    Repositories,
}

impl ScopeChoice {
    /// The choice that shows `scope` best.
    pub(crate) fn of(scope: &Scope) -> Self {
        if !scope.repositories.is_empty() {
            Self::Repositories
        } else if scope.any_computer {
            Self::AnyComputer
        } else {
            Self::ThisComputer
        }
    }

    /// The scope this choice keeps, for `computer`; `repositories` is the
    /// form's comma or newline separated list.
    pub(crate) fn scope(self, computer: &str, repositories: &str) -> Scope {
        match self {
            Self::AnyComputer => Scope {
                any_computer: true,
                ..Scope::default()
            },
            Self::ThisComputer => Scope::only(computer),
            Self::Repositories => Scope {
                repositories: repositories
                    .split([',', '\n', ' '])
                    .filter_map(normalize_repository)
                    .collect(),
                ..Scope::only(computer)
            },
        }
    }
}

/// How an entry's scope reads in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScopeSummary {
    Anywhere,
    AnyComputer,
    ThisComputer,
    Computers(usize),
    Repositories(usize),
}

impl ScopeSummary {
    pub(crate) fn of(scope: &Scope, computer: &str) -> Self {
        if is_open(scope) {
            Self::Anywhere
        } else if !scope.repositories.is_empty() {
            Self::Repositories(scope.repositories.len())
        } else if scope.any_computer {
            Self::AnyComputer
        } else if scope.is_only(computer) {
            Self::ThisComputer
        } else {
            Self::Computers(scope.computers.len())
        }
    }
}

/// The sync badge: Synced, Leased from its owner, or Local only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SyncBadge {
    Synced,
    Leased(String),
    Local,
}

impl SyncBadge {
    pub(crate) fn of(sync: &SyncMode) -> Self {
        match sync {
            SyncMode::Replicate => Self::Synced,
            SyncMode::BrokeredLease { refresh_owner } => Self::Leased(refresh_owner.clone()),
            SyncMode::LocalOnly => Self::Local,
        }
    }
}
