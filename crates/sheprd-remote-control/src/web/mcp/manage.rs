//! Extended management stays separate from the deployed list/change schema.
//! No serialized Server, Record, provider error or review body leaves this host.
use super::{ApiError, Device, Shared};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use sheprd_chat_protocol::Agent;
use sheprd_mcp::gateway::{
    self, Auth, Config, Error, Policy, Result, Server, Settings,
    review::{self, Action, Change, Stage},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;

type Reply<T> = std::result::Result<Json<T>, ApiError>;
type Folders = BTreeMap<String, String>;
fn folders(layout: &crate::hub::Layout) -> Folders {
    layout
        .workspaces
        .iter()
        .take(256)
        .filter_map(|w| {
            let path = Path::new(w.checkout_folder()?);
            let id = gateway::folder_id(path).ok()?;
            Some((
                id,
                w.label
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(96)
                    .collect(),
            ))
        })
        .collect()
}
async fn run<T: Serialize + Send + 'static>(
    state: Shared,
    f: impl FnOnce(&Config, &Shared) -> Result<T> + Send + 'static,
) -> Reply<T> {
    if state.demo {
        return Err(ApiError::Invalid("MCP is unavailable in demo mode"));
    }
    tokio::task::spawn_blocking(move || f(&Config::local()?, &state))
        .await
        .map_err(|_| ApiError::Invalid("MCP interrupted. Refresh before trying again."))?
        .map(Json)
        .map_err(|e| {
            ApiError::Invalid(match e {
                Error::Changed => "Settings changed or request expired. Refresh and review again.",
                Error::Home => "Waiting for the sign-in home computer.",
                Error::SignIn => "Complete sign-in on this computer.",
                Error::Limit => "MCP limit reached. Reduce the selection.",
                Error::Invalid | Error::SecretCommand => {
                    "Check the target, access rules, approval and sync settings."
                }
                Error::Store(_) => "Unlock the computer’s credential store.",
                _ => "Check Settings → MCP on the computer and refresh.",
            })
        })
}
#[derive(Serialize)]
pub(in crate::web) struct Overview {
    schema: u8,
    pending: Option<Receipt>,
    features: Vec<&'static str>,
    online: bool,
    sync: bool,
    sync_revision: String,
    folders: Folders,
    agents: BTreeMap<String, String>,
    unsupported: Vec<&'static str>,
    servers: Vec<Row>,
    catalogue: Vec<Preset>,
    inventory: Vec<gateway::Inventory>,
}
#[derive(Serialize)]
struct Preset {
    installed: Option<Uuid>,
    name: &'static str,
    url: &'static str,
}
#[derive(Serialize)]
struct Row {
    id: Uuid,
    name: String,
    revision: String,
    enabled: bool,
    approved: bool,
    shared: bool,
    auth: &'static str,
    signed: Option<bool>,
    command: bool,
    home: Option<String>,
    borrowed: bool,
    agents: BTreeSet<String>,
    tools: BTreeSet<String>,
    policy: Policy,
    peers: Vec<String>,
}
fn snapshot(c: &Config, folders: Folders, members: BTreeMap<String, String>) -> Result<Overview> {
    let settings = c.read()?;
    let connections = gateway::connections(c);
    let online = connections.as_ref().is_ok_and(|c| c.management);
    let cached = connections.unwrap_or_default();
    let mut servers = Vec::new();
    for r in settings.active() {
        let server = &r.server;
        let auth = match server.auth {
            Auth::None if !server.secret_env.is_empty() => "environment",
            Auth::None => "none",
            Auth::Oauth => "oauth",
            Auth::Bearer => "bearer",
            Auth::Header => "header",
        };
        let borrowed = r.shared && server.auth == Auth::Oauth && r.home != settings.member;
        let peers = cached
            .peers
            .get(&r.key()?)
            .into_iter()
            .flatten()
            .take(16)
            .map(|p| p.chars().take(96).collect())
            .collect();
        servers.push(Row {
            id: r.id,
            name: server.name.clone(),
            revision: settings.revision(r)?,
            enabled: server.enabled,
            approved: settings.trusted(r),
            shared: r.shared,
            auth,
            signed: c.signed_in(r).ok(),
            command: server.command.is_some(),
            borrowed,
            home: members.get(&r.home).cloned(),
            agents: server.agents.clone(),
            tools: server.tools.clone(),
            policy: settings.policy(r),
            peers,
        });
    }
    let mut agents: BTreeMap<_, _> = Agent::ALL
        .iter()
        .map(|a| (a.name().to_owned(), a.display_name().to_owned()))
        .collect();
    agents.insert("external".into(), "Terminal clients".into());
    agents.insert("custom".into(), "Custom ACP".into());
    let mut features = vec!["remove", "enable", "forget"];
    if online {
        features.extend([
            "inventory",
            "access",
            "review",
            "add",
            "import",
            "login",
            "approve",
            "test",
            "reconnect",
        ]);
    }
    if online && !members.is_empty() {
        features.push("sync");
        if settings.sync && !settings.member.is_empty() {
            features.push("share")
        }
    }
    Ok(Overview {
        schema: 1,
        pending: None,
        features,
        online,
        sync: settings.sync,
        sync_revision: Change::sync_revision(&settings)?,
        folders,
        agents,
        unsupported: vec!["pi"],
        servers,
        inventory: cached.inventory,
        catalogue: gateway::RECOMMENDED
            .iter()
            .map(|&(name, url)| Preset {
                name,
                url,
                installed: settings
                    .active()
                    .find(|r| r.server.url.as_deref() == Some(url))
                    .map(|r| r.id),
            })
            .collect(),
    })
}
pub(in crate::web) async fn overview(
    State(state): State<Shared>,
    Device(device): Device,
) -> Reply<Overview> {
    run(state, move |c, state| {
        let members = state
            .fleet
            .as_ref()
            .and_then(|f| crate::fleet::ask::view(f))
            .into_iter()
            .flat_map(|v| v.members)
            .map(|m| (m.id, m.name))
            .collect();
        let mut result = snapshot(c, folders(&state.hub.layout()), members)?;
        result.pending = review::active(&device.0)?.map(|(id, stage)| Receipt {
            id: Some(id),
            stage,
            count: None,
        });
        Ok(result)
    })
    .await
}

#[derive(Serialize)]
pub(in crate::web) struct Candidate {
    id: String,
    source: &'static str,
    name: String,
    command: bool,
}
fn candidates() -> Result<Vec<(Candidate, Server)>> {
    gateway::sourced_candidates()?
        .into_iter()
        .map(|(source, s)| {
            let id = gateway::digest(&(source, &s))?;
            Ok((
                Candidate {
                    id,
                    source,
                    name: s.name.clone(),
                    command: s.command.is_some(),
                },
                s,
            ))
        })
        .collect()
}
pub(in crate::web) async fn imports(
    State(state): State<Shared>,
    _device: Device,
) -> Reply<Vec<Candidate>> {
    run(state, |_, _| {
        Ok(candidates()?
            .into_iter()
            .map(|(candidate, _)| candidate)
            .collect())
    })
    .await
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::web) enum Request {
    Review {
        id: Uuid,
        revision: String,
        action: ReviewAction,
    },
    Set {
        id: Uuid,
        revision: String,
        enabled: bool,
    },
    Forget {
        id: Uuid,
        revision: String,
    },
    Reconnect {
        id: Uuid,
        revision: String,
    },
    Test {
        id: Uuid,
        revision: String,
    },
    Remove {
        id: Uuid,
        revision: String,
    },
    Sync {
        revision: String,
        enabled: bool,
    },
    Add {
        server: Server,
        policy: Policy,
    },
    Import {
        ids: BTreeSet<String>,
        #[serde(default)]
        agents: BTreeSet<String>,
        #[serde(default)]
        tools: BTreeSet<String>,
        #[serde(default)]
        policy: Policy,
    },
    Access {
        id: Uuid,
        revision: String,
        agents: BTreeSet<String>,
        tools: BTreeSet<String>,
        policy: Policy,
    },
    Status {
        id: Uuid,
        cancel: bool,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::web) enum ReviewAction {
    Approve,
    Share,
    Login,
}
#[derive(Serialize)]
pub(in crate::web) struct Receipt {
    stage: Stage,
    id: Option<Uuid>,
    count: Option<usize>,
}
fn checked<'a>(
    settings: &'a Settings,
    id: Uuid,
    revision: &str,
    require_trust: bool,
) -> Result<&'a gateway::Record> {
    let r = settings
        .active()
        .find(|r| r.id == id)
        .ok_or(Error::Changed)?;
    if settings.revision(r)? != revision {
        return Err(Error::Changed);
    }
    if require_trust && !settings.trusted(r) {
        return Err(Error::Invalid);
    }
    Ok(r)
}
fn narrower(old: &BTreeSet<String>, next: &BTreeSet<String>) -> bool {
    old.is_empty() || (!next.is_empty() && next.is_subset(old))
}
fn check_policy(policy: &Policy, old: &Policy, folders: &Folders) -> Result<()> {
    if policy.folders.len() > 512
        || policy.folders.keys().chain(old.folders.keys()).any(|key| {
            !folders.contains_key(key) && policy.folders.get(key) != old.folders.get(key)
        })
    {
        return Err(Error::Changed);
    }
    Ok(())
}
fn validate_draft(server: &Server) -> Result<()> {
    server.validate()?;
    if !server.env.is_empty()
        || server.args.len() > 128
        || server.secret_env.len() > 64
        || server
            .command
            .as_ref()
            .is_some_and(|v| !server.secret_env.is_empty() && !Path::new(v).is_absolute())
    {
        return Err(Error::Invalid);
    }
    for value in server
        .args
        .iter()
        .chain(server.command.iter())
        .chain(server.client_id.iter())
        .chain(server.url.iter())
    {
        let lower = value.to_ascii_lowercase();
        if value.len() > 2048
            || value.chars().any(char::is_control)
            || [
                "bearer ",
                "authorization:",
                "--token",
                "--api-key",
                "--password",
                "secret=",
                "token=",
                "api_key=",
                "password=",
            ]
            .iter()
            .any(|k| lower.contains(*k))
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}
fn execute(c: &Config, owner: String, folders: Folders, req: Request) -> Result<Receipt> {
    let mut done = Receipt {
        stage: Stage::Completed,
        id: None,
        count: None,
    };
    if let Request::Status { id, cancel } = req {
        return Ok(Receipt {
            stage: review::status(&owner, id, cancel)?,
            id: Some(id),
            count: None,
        });
    }
    let settings = c.read()?;
    let remove = matches!(req, Request::Remove { .. });
    let proposal = match req {
        Request::Status { .. } => return Err(Error::Invalid),
        Request::Set {
            id, ref revision, ..
        }
        | Request::Remove { id, ref revision } => {
            let value = if let Request::Set { enabled, .. } = req {
                Some(enabled)
            } else {
                None
            };
            c.edit(|s| {
                let old = checked(s, id, revision, true)?.clone();
                let mut next = old.clone();
                next.deleted = remove;
                if let Some(enabled) = value {
                    next.server.enabled = enabled
                }
                s.put(Some(&old), next)
            })?;
            return Ok(done);
        }
        Request::Forget { id, revision } => {
            c.forget_at(checked(&settings, id, &revision, true)?, Some(&revision))?;
            return Ok(done);
        }
        Request::Reconnect { id, revision } => {
            let r = checked(&settings, id, &revision, true)?;
            done.count = Some(gateway::reconnect(c, r.server.name.clone(), revision)?);
            return Ok(done);
        }
        Request::Test { id, revision } => {
            let r = checked(&settings, id, &revision, true)?;
            if !r.server.enabled {
                return Err(Error::Invalid);
            }
            done.count = Some(gateway::probe(c, r)?);
            return Ok(done);
        }
        Request::Sync { revision, enabled } => Change::Sync { revision, enabled },
        Request::Import {
            ids,
            agents,
            tools,
            policy,
        } => {
            check_policy(&policy, &Policy::default(), &folders)?;
            if ids.is_empty() || ids.len() > 8 {
                return Err(Error::Limit);
            }
            let mut servers = Vec::new();
            for (candidate, mut server) in candidates()? {
                if ids.contains(&candidate.id) {
                    server.agents.clone_from(&agents);
                    server.tools.clone_from(&tools);
                    validate_draft(&server)?;
                    server.enabled = true;
                    servers.push(server)
                }
            }
            if servers.len() != ids.len() {
                return Err(Error::Changed);
            }
            Change::Add { servers, policy }
        }
        Request::Add { mut server, policy } => {
            validate_draft(&server)?;
            check_policy(&policy, &Policy::default(), &folders)?;
            server.enabled = true;
            Change::Add {
                servers: vec![server],
                policy,
            }
        }
        Request::Review {
            id,
            revision,
            action,
        } => {
            let r = checked(
                &settings,
                id,
                &revision,
                !matches!(action, ReviewAction::Approve),
            )?;
            let action = match action {
                ReviewAction::Approve if !settings.trusted(r) => Action::Approve,
                ReviewAction::Share if !r.shared && settings.sync => Action::Share,
                ReviewAction::Login if r.server.auth == Auth::Oauth => Action::Login,
                _ => return Err(Error::Invalid),
            };
            Change::Update {
                revision,
                record: Box::new(r.clone()),
                action,
            }
        }
        Request::Access {
            id,
            revision,
            agents,
            tools,
            policy,
        } => {
            let r = checked(&settings, id, &revision, true)?;
            let old = settings.policy(r);
            check_policy(&policy, &old, &folders)?;
            let restrict = narrower(&r.server.agents, &agents)
                && narrower(&r.server.tools, &tools)
                && policy.restricts(&old);
            let change = Change::Update {
                revision,
                record: Box::new(r.clone()),
                action: Action::Access {
                    agents,
                    tools,
                    policy,
                },
            };
            if restrict {
                c.edit(|s| change.apply(s))?;
                return Ok(done);
            }
            change
        }
    };
    proposal.apply(&mut settings.clone())?;
    let id = review::submit(owner, proposal, folders)?;
    Ok(Receipt {
        stage: Stage::Pending,
        id: Some(id),
        count: None,
    })
}
pub(in crate::web) async fn change(
    State(state): State<Shared>,
    Device(device): Device,
    body: std::result::Result<Json<Request>, axum::extract::rejection::JsonRejection>,
) -> Reply<Receipt> {
    let Json(req) =
        body.map_err(|_| ApiError::Invalid("Invalid MCP request. Check the fields and size."))?;
    run(state, move |c, state| {
        if !matches!(
            req,
            Request::Set { .. }
                | Request::Forget { .. }
                | Request::Remove { .. }
                | Request::Status { .. }
        ) && !gateway::connections(c)?.management
        {
            return Err(Error::Invalid);
        }
        if matches!(
            req,
            Request::Sync { .. }
                | Request::Review {
                    action: ReviewAction::Share,
                    ..
                }
        ) && state
            .fleet
            .as_ref()
            .and_then(|f| crate::fleet::ask::view(f))
            .is_none()
        {
            return Err(Error::Invalid);
        }
        let folders = if matches!(
            req,
            Request::Add { .. } | Request::Access { .. } | Request::Import { .. }
        ) {
            folders(&state.hub.layout())
        } else {
            Folders::new()
        };
        execute(c, device.0, folders, req)
    })
    .await
}
