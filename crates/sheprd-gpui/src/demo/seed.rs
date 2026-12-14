//! Seeds Phase 4 demo providers and profile data when the demo app starts:
//! in-process GitHub transport, in-process Beads provider, Traces transcripts,
//! Memory SQLite entries, and a sample sandboxed Luau mod.

use super::Profile;
use sheprd_demo::{
    Journal,
    beads::DemoBeads,
    github::{DemoGitHub, Reply},
};
use sheprd_github::{Transport, TransportMethod, TransportRequest, TransportResponse};
use std::{
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

struct GitHubAdapter(DemoGitHub);

impl Transport for GitHubAdapter {
    fn send(&self, request: TransportRequest<'_>) -> sheprd_github::Result<TransportResponse> {
        let method = match request.method {
            TransportMethod::Get => "GET",
            TransportMethod::Post => "POST",
            TransportMethod::Put => "PUT",
        };
        Ok(match self.0.handle(method, request.path, request.body) {
            Reply::Json(status, value) => TransportResponse::json(status, &value),
            Reply::Text(status, text) => TransportResponse::text(status, text),
        })
    }
}

struct BeadsAdapter(DemoBeads);

impl sheprd_orchestrator::beads::DemoProvider for BeadsAdapter {
    fn sync(
        &self,
        source: &sheprd_orchestrator::SourceKey,
    ) -> sheprd_orchestrator::Result<(Vec<u8>, Vec<u8>)> {
        Ok(self.0.sync(&source.repository))
    }

    fn delete(
        &self,
        source: &sheprd_orchestrator::SourceKey,
        id: &str,
    ) -> sheprd_orchestrator::Result<()> {
        self.0.delete(&source.repository, id);
        Ok(())
    }

    fn claim(
        &self,
        source: &sheprd_orchestrator::SourceKey,
        id: &str,
    ) -> sheprd_orchestrator::Result<Option<String>> {
        Ok(self.0.claim(&source.repository, id))
    }

    fn release(
        &self,
        source: &sheprd_orchestrator::SourceKey,
        id: &str,
        holder: &str,
    ) -> sheprd_orchestrator::Result<()> {
        self.0.release(&source.repository, id, holder);
        Ok(())
    }
}

/// Installs the in-process GitHub & Beads providers and seeds Traces, Memory,
/// and the sample Luau mod inside `profile`.
pub(super) fn install(
    profile: &Profile,
    local_host: &str,
    local_projects: &[String],
    journal: &Journal,
    failing_pr_checks: bool,
) {
    sheprd_github::install_transport(Arc::new(GitHubAdapter(DemoGitHub::new(
        local_host,
        journal.clone(),
        failing_pr_checks,
    ))));
    sheprd_orchestrator::beads::install_demo_provider(Arc::new(BeadsAdapter(DemoBeads::new(
        local_host,
        journal.clone(),
    ))));

    let projects_dir = profile.projects().join(local_host);
    if let Err(error) =
        sheprd_demo::traces::seed(&profile.root().join("home"), &projects_dir, local_projects)
    {
        tracing::warn!(%error, "Could not seed demo trace transcripts");
    }
    seed_memory(&projects_dir, local_projects);
    seed_library(local_host, local_projects);
    if let Err(error) = seed_sample_mod(&profile.root().join("config")) {
        tracing::warn!(%error, "Could not seed demo sample mod");
    }
}

/// Gives the demo's library a few made-up things its agents sent.
fn seed_library(local_host: &str, projects: &[String]) {
    let Some(path) = sheprd_library::path() else {
        return;
    };
    if path.exists() {
        return;
    }
    let Ok(mut library) = sheprd_library::Library::open(&path) else {
        return;
    };
    let host = sheprd_library::Host {
        id: "demo".to_owned(),
        label: local_host.to_owned(),
    };
    for new in crate::library::sample::items(projects) {
        if let Err(error) = library.record(&host, new) {
            tracing::warn!(%error, "Could not seed the demo library");
        }
    }
}

fn seed_memory(projects_dir: &Path, projects: &[String]) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    for project in projects.iter().take(4) {
        let dir = projects_dir.join(project);
        let Ok(checkout) = sheprd_memory::Checkout::find(&dir) else {
            continue;
        };
        let Some(db_path) = sheprd_memory::path(&checkout.common_dir) else {
            continue;
        };
        if db_path.exists() {
            continue;
        }
        let Ok(mut store) = sheprd_memory::Memory::open(&db_path) else {
            continue;
        };
        let branch = checkout.branch();
        let entries = [
            (
                sheprd_memory::Kind::Command,
                Some("Run quick checks"), // i18n: data
                // i18n: data
                format!("Run `cargo test -p {project} --lib` before opening a PR."),
                true,
                None,
            ),
            (
                sheprd_memory::Kind::Decision,
                Some("Keep wire protocol additive"), // i18n: data
                format!(
                    // i18n: data
                    "New fields in {project} stay optional with defaults for backwards compatibility."
                ),
                true,
                None,
            ),
            (
                sheprd_memory::Kind::Gotcha,
                Some("Avoid blocking the UI thread"), // i18n: data
                // i18n: data
                "Disk and network reads run on background workers and deliver snapshots on tick."
                    .to_owned(),
                false,
                branch.as_deref(),
            ),
            (
                sheprd_memory::Kind::Handoff,
                Some("Active branch status"), // i18n: data
                format!(
                    // i18n: data
                    "Core implementation in {project} is done; verifying edge-case retry tests."
                ),
                false,
                branch.as_deref(),
            ),
        ];
        for (i, (kind, name, text, pinned, br)) in entries.into_iter().enumerate() {
            let _ = store.add(
                &sheprd_memory::New {
                    branch: br,
                    name,
                    kind,
                    text: &text,
                    details: None,
                    pinned,
                },
                now - (i as i64) * 3600,
            );
        }
    }
}

pub(crate) fn seed_sample_mod(config_home: &Path) -> std::io::Result<()> {
    let dir = config_home
        .join(sheprd_client::local_path::CONFIG_DIR_NAME)
        .join("gpui-mods")
        .join("demo-pulse");
    if dir.join("mod.toml").exists() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("mod.toml"),
        // i18n: data
        r#"name = "demo-pulse"
api = 1
places = []

[activity]
title = "Demo Pulse"
icon = "icon.svg"
"#,
    )?;
    std::fs::write(
        dir.join("icon.svg"),
        // i18n: data
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><polyline points="1 9 4 9 6 3 10 13 12 9 15 9"/></svg>
"#,
    )?;
    std::fs::write(
        dir.join("main.luau"),
        // i18n: data
        r#"local ui = require("@sheprd/ui")

return sheprd.mod {
    watch = { "agents", "workspaces" },
    init = function()
        return { clicks = 0 }
    end,
    update = function(state, msg)
        if msg == "ping" then
            state.clicks += 1
        end
        return state
    end,
    view = function(state, app)
        local working = #app.agents.working
        local blocked = #app.agents.blocked
        local spaces = #app.workspaces
        return ui.column {
            gap = "normal",
            ui.text { text = "Demo Pulse", size = "large", weight = "bold" },
            ui.row {
                gap = "small",
                ui.badge { text = string.format("%d working", working), tone = "accent" },
                ui.badge { text = string.format("%d blocked", blocked), tone = "attention" },
                ui.badge { text = string.format("%d spaces", spaces), tone = "muted" },
            },
            ui.text { text = "Sample sandboxed Luau mod shipped with demo mode.", tone = "muted" },
            ui.button { label = string.format("Ping (%d)", state.clicks), msg = "ping" },
        }
    end,
}
"#,
    )?;
    Ok(())
}
