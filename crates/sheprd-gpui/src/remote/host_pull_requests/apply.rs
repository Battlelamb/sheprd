//! A window's side of host reports: each SSH device with a fresh report
//! shows its checkouts' pull requests from it, under a view of their own,
//! and its own lookups stop until the report goes stale. A checkout the
//! report does not answer yet records nothing, so it reads as not looked
//! up rather than as having no pull request.

use super::HostPullRequests;
use crate::{
    SheprdWindow,
    pull_request::{
        Input, Origin, PullRequest, Reported, ReportedDetails, View, session_workspace_input,
    },
};
use gpui::Context;
use sheprd_client::ConnectTarget;
use sheprd_github::Server;
use sheprd_remote_control::control::{
    pull_requests::{PullRequests, WorkspacePullRequest},
    recommendations::PrFacts,
};
use std::time::Instant;

/// The account key of a reported view. GitHub logins never start with
/// `@`, so it names no account set.
pub(crate) const HOST_LOGIN: &str = "@host";

/// What a device's report says of each checkout it answered.
pub(crate) type Answers = Vec<(Input, Option<WorkspacePullRequest>)>;

/// A device's answers as last copied into the store, and the report they
/// came from.
#[derive(Debug)]
pub(crate) struct Shown {
    answers: Answers,
    at: Instant,
}

impl SheprdWindow {
    /// The view of a device whose own daemon reports its pull requests,
    /// while its report is shown.
    pub(crate) fn reported_pr_view(&self, index: usize) -> Option<View> {
        let endpoint = self.endpoints.get(index)?;
        endpoint.reported_prs.as_ref()?;
        let ConnectTarget::Ssh { target, .. } = &endpoint.connection.target else {
            return None;
        };
        Some(reported_view(target))
    }

    /// The host-reported pull request facts for `input`, when the device is
    /// showing a host report. Returns `Some(None)` if the host has no facts
    /// for `input` (for example, an older daemon or a closed/merged PR) so
    /// callers do not rebuild facts from the badge-only cached pull request.
    pub(crate) fn reported_pr_facts(&self, index: usize, input: &Input) -> Option<Option<PrFacts>> {
        let shown = self.endpoints.get(index)?.reported_prs.as_ref()?;
        Some(
            shown
                .answers
                .iter()
                .find(|(known, _)| known == input)
                .and_then(|(_, entry)| entry.as_ref())
                .and_then(|entry| entry.facts.clone()),
        )
    }

    /// Copies each SSH device's fresh report into the store, and forgets
    /// a stale one. Whether anything shown changed.
    pub(crate) fn apply_reported_pull_requests(&mut self, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let mut changed = false;
        for index in 0..self.endpoints.len() {
            let endpoint = &self.endpoints[index];
            let ConnectTarget::Ssh { target, .. } = &endpoint.connection.target else {
                continue;
            };
            let view = reported_view(target);
            let live = if index == self.selected_endpoint {
                &self.live
            } else {
                &endpoint.live
            };
            // Workspace IDs mean something only in the session they came
            // from: a report of another boot of the host's Herdr waits.
            let boot = live
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.boot_id.as_str());
            let report = HostPullRequests::report(cx, &endpoint.id)
                .filter(|report| boot.is_none_or(|boot| boot == report.shown.boot_id));
            let Some(report) = report else {
                if self.endpoints[index].reported_prs.take().is_some() {
                    self.menu.pr_cache.report(&view, Vec::new(), now);
                    changed = true;
                }
                continue;
            };
            let answers = self.reported_answers(index, &view.origin, &report.shown);
            // Unchanged answers are copied again only when the shared store
            // evicted some of them for other devices', and once per report:
            // devices with more answers than the store keeps would otherwise
            // evict each other's every frame.
            let held = |answers: &Answers| {
                self.menu
                    .pr_cache
                    .holds(&view, answers.iter().map(|(input, _)| input))
            };
            if let Some(shown) = self.endpoints[index].reported_prs.as_mut()
                && shown.answers == answers
                && (shown.at == report.at || held(&shown.answers))
            {
                shown.at = report.at;
                continue;
            }
            let values = answers
                .iter()
                .map(|(input, entry)| (input.clone(), entry.as_ref().map(reported_pull_request)))
                .collect();
            self.menu.pr_cache.report(&view, values, now);
            self.endpoints[index].reported_prs = Some(Shown {
                answers,
                at: report.at,
            });
            changed = true;
        }
        if changed {
            self.sync_pr_scope();
        }
        changed
    }

    /// Each of the device's checkouts the report answers, keyed as its rows
    /// read them, with the badge it gives the workspace, or none when it
    /// says the workspace has none; matched by ID and checked against its
    /// folder and branch. A badge linking off the forges this computer
    /// knows is left out, as unanswered: the device chose that link.
    fn reported_answers(&self, index: usize, origin: &Origin, shown: &PullRequests) -> Answers {
        let sessions = self.sessions(index);
        let merged = sessions.merged();
        let mut answers: Answers = Vec::new();
        for workspace in &merged.workspaces {
            let Some(input) = session_workspace_input(workspace, origin) else {
                continue;
            };
            if answers.iter().any(|(known, _)| *known == input) {
                continue;
            }
            let branch = workspace.branch.as_deref().unwrap_or_default();
            let names = |id: &str, cwd: &str, at: &str| {
                at == branch && cwd == workspace.cwd && id == workspace.id
            };
            let place = |cwd: &str, at: &str| at == branch && cwd == workspace.cwd;
            let entry = shown
                .entries
                .iter()
                .find(|entry| names(&entry.workspace_id, &entry.cwd, &entry.branch))
                .or_else(|| {
                    shown
                        .entries
                        .iter()
                        .find(|entry| place(&entry.cwd, &entry.branch))
                });
            if let Some(entry) = entry {
                // A link off the known forges answers nothing.
                if self.known_forge(&entry.url) {
                    answers.push((input, Some(entry.clone())));
                }
                continue;
            }
            // Commits no pull request carries, or a lookup that found none.
            let none = shown
                .unopened
                .iter()
                .any(|entry| place(&entry.cwd, &entry.branch))
                || shown
                    .absent
                    .iter()
                    .any(|entry| place(&entry.cwd, &entry.branch));
            if none {
                answers.push((input, None));
            }
        }
        answers
    }

    /// Whether `url` is on GitHub.com, a GHE.com tenant, or an Enterprise
    /// Server an account here signs in to.
    pub(crate) fn known_forge(&self, url: &str) -> bool {
        let Ok(url) = url::Url::parse(url) else {
            return false;
        };
        let Some(name) = url.host_str() else {
            return false;
        };
        let host = match url.port() {
            Some(port) => format!("{name}:{port}"),
            None => name.to_owned(),
        };
        let tenant = name
            .strip_suffix(".ghe.com")
            .is_some_and(|tenant| !tenant.is_empty() && !tenant.contains('.'));
        let Some(server) = Server::of_host(&host) else {
            return false;
        };
        server == Server::GitHub
            || (tenant && url.port().is_none())
            || self
                .menu
                .github_accounts
                .iter()
                .any(|account| account.server == server)
    }
}

fn reported_view(target: &str) -> View {
    View {
        origin: Origin::Ssh(target.to_owned()),
        login: HOST_LOGIN.to_owned(),
    }
}

fn reported_pull_request(entry: &WorkspacePullRequest) -> PullRequest {
    PullRequest::reported(&Reported {
        number: entry.number,
        url: &entry.url,
        title: &entry.title,
        state: entry.state,
        tone: entry.tone,
        branch: &entry.branch,
        head_oid: &entry.head_oid,
        details: entry.details.as_ref().map(|details| ReportedDetails {
            base: &details.base,
            additions: details.additions,
            deletions: details.deletions,
            changed_files: details.changed_files,
        }),
    })
}
