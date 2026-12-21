//! The GitHub account each host's repositories are read as.

use super::OrchestratorView;
use gpui::Context;

impl OrchestratorView {
    /// The account GitHub is read as on `target`, and whether it is certain
    /// that no account is signed in anywhere, which leaves the GitHub items
    /// out of the lists. A change syncs that host's repositories again at
    /// once; a changed account also reads the open pull request again.
    pub(crate) fn set_github(
        &mut self,
        target: &sheprd_client::ConnectTarget,
        token: Option<crate::github::Tokens>,
        login: Option<String>,
        signed_out: bool,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        let mut hidden = false;
        for repo in self
            .repos
            .iter_mut()
            .filter(|repo| repo.remote.is_none() && repo.request.target == *target)
        {
            repo.login = login.clone();
            let same = match (&token, &repo.request.token) {
                (Some(new), Some(old)) => new.same(old),
                (None, None) => true,
                _ => false,
            };
            if same && repo.github_signed_out == signed_out {
                continue;
            }
            repo.request.token = token.clone();
            repo.github_signed_out = signed_out;
            if signed_out {
                // The worker can be busy with a read for a long time.
                repo.snapshot.hide_github();
                hidden = true;
            }
            if let Some(service) = &repo.service {
                service.set_github_signed_out(signed_out);
                service.refresh(token.clone());
            }
            changed |= !same;
        }
        if hidden {
            self.refresh_rows();
            cx.notify();
        }
        if !changed {
            return;
        }
        // What the old account read goes, and the open pull request is read
        // again as the new one: a lookup made signed out was dropped.
        self.pr.track(None);
        self.reload_pull_request();
        self.follow_pull_request();
        cx.notify();
    }
}
