//! MCP gateway preferences. All store, process and network work runs off the UI thread.
mod render;

use super::{SettingsWindow, providers::provider_input};
use crate::{
    cli::control::McpClient, control::protocol::app::McpAction, i18n::fl, search_input::SearchInput,
};
use gpui::{prelude::*, *};
use secrecy::SecretString;
use sheprd_mcp::gateway::review::{Review, Stage};
use sheprd_mcp::gateway::{Auth, Config, Error, Preset, Record, Server, Settings};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(super) struct Page {
    pub(super) phone: Option<Review>,
    pub(super) settings: Settings,
    pub(super) signed: Vec<String>,
    pub(super) connections: sheprd_mcp::gateway::Connections,
    pub(super) npx_available: Option<bool>,
    pub(super) playwright_headless: bool,
    pub(super) selected_preset: Option<Preset>,
    pub(super) fields: Vec<Entity<SearchInput>>,
    pub(super) auth: Auth,
    pub(super) workspace: bool,
    pub(super) editing: Option<Record>,
    pub(super) confirm: Option<Record>,
    pub(super) review: Option<(String, McpAction)>,
    pub(super) imports: Vec<Server>,
    pub(super) busy: bool,
    pub(super) status: Option<String>,
    pub(super) error: Option<String>,
    pub(super) cancel: Option<Arc<AtomicBool>>,
}

impl Drop for Page {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed)
        }
    }
}

pub(super) enum Task {
    Accept(Review),
    Decline(Review),
    Load,
    Import,
    Sync,
    Put(Option<Record>, Box<Record>),
    Probe(Record),
    Forget(Record),
    Secret(Record, SecretString),
    Login(Record),
    Copy(McpClient),
}

struct Loaded {
    phone: Option<Review>,
    settings: Settings,
    signed: Vec<String>,
    connections: sheprd_mcp::gateway::Connections,
    npx_available: bool,
    imports: Option<Vec<Server>>,
    store_error: Option<String>,
    count: Option<(String, usize)>,
    copy: Option<String>,
}

fn load(task: Task) -> sheprd_mcp::gateway::Result<Loaded> {
    let c = Config::local()?;
    let mut imports = None;
    let mut count = None;
    let mut copy = None;
    match task {
        Task::Load => {}
        Task::Accept(_) => return Err(Error::Invalid),
        Task::Decline(item) => item.decline(&c)?,
        Task::Probe(r) => {
            count = Some((r.server.name.clone(), sheprd_mcp::gateway::probe(&c, &r)?))
        }
        Task::Copy(client) => {
            copy = Some(crate::mcp::setup::gateway(client).ok_or(Error::Invalid)?)
        }
        Task::Import => imports = Some(sheprd_mcp::gateway::candidates()?),
        Task::Sync => c.edit(|s| {
            s.sync = !s.sync;
            Ok(())
        })?,
        Task::Put(old, next) => c.edit(|s| s.put(old.as_ref(), *next))?,
        Task::Forget(r) => c.forget(&r)?,
        Task::Secret(r, value) => c.save_secret(&r, value)?,
        Task::Login(_) => return Err(Error::Invalid),
    }
    let settings = c.read()?;
    let mut signed = vec![];
    let mut store_error = None;
    for r in settings.active().filter(|r| r.server.requires_secret()) {
        match c.signed_in(r) {
            Ok(true) => signed.push(r.server.name.clone()),
            Ok(false) => {}
            Err(e) => {
                // A locked keyring must not hide the server list or its controls.
                store_error = Some(e.to_string());
                break;
            }
        }
    }
    let connections = if settings.active().next().is_some() {
        sheprd_mcp::gateway::connections(&c).unwrap_or_default()
    } else {
        Default::default()
    };
    let npx_available = sheprd_mcp::gateway::command_available("npx");
    Ok(Loaded {
        phone: sheprd_mcp::gateway::review::pending(&c).ok().flatten(),
        connections,
        npx_available,
        store_error,
        settings,
        signed,
        imports,
        count,
        copy,
    })
}

pub(super) fn server_target_summary(server: &Server) -> String {
    if let Some(url) = &server.url {
        return url.clone();
    }
    let Some(command) = &server.command else {
        return String::new();
    };
    if server.args.is_empty() {
        return command.clone();
    }
    let full = format!("{command} {}", server.args.join(" "));
    if full.chars().count() > 96 {
        let truncated: String = full.chars().take(95).collect();
        format!("{truncated}…")
    } else {
        full
    }
}

pub(super) fn labels() -> [String; 8] {
    [
        fl!("settings-mcp-name"),
        fl!("settings-mcp-target"),
        fl!("settings-mcp-args"),
        fl!("settings-mcp-agents"),
        fl!("settings-mcp-tools"),
        fl!("settings-mcp-header"),
        fl!("settings-mcp-secret"),
        fl!("settings-mcp-search"),
    ]
}

impl SettingsWindow {
    pub(super) fn open_gateway(&mut self, cx: &mut Context<Self>) {
        if self.gateway.fields.is_empty() {
            for (i, label) in labels().into_iter().enumerate() {
                self.gateway.fields.push(provider_input(
                    move || label.clone(),
                    "",
                    i == 6,
                    &self.config,
                    &self.theme,
                    cx,
                ));
            }
            cx.subscribe(
                &self.gateway.fields[7],
                |_, _, _: &crate::search_input::Changed, cx| cx.notify(),
            )
            .detach();
            self.gateway.auth = Auth::Oauth;
        }
        self.gateway_task(Task::Load, cx)
    }

    pub(super) fn review_gateway(
        &mut self,
        name: String,
        action: McpAction,
        cx: &mut Context<Self>,
    ) {
        if self.gateway.fields.is_empty() {
            self.open_gateway(cx)
        }
        self.gateway.review = Some((name, action));
        cx.notify();
    }

    pub(super) fn gateway_preset_record(&self, preset: Preset) -> Option<&Record> {
        self.gateway
            .settings
            .active()
            .find(|r| preset.matches_server(&r.server))
    }

    pub(super) fn gateway_add_preset(
        &mut self,
        preset: Preset,
        headless: bool,
        cx: &mut Context<Self>,
    ) {
        let mut server = preset.to_server();
        if self.gateway.settings.find(&server.name).is_ok() {
            let base = server.name.clone();
            let mut candidate = format!("{base}-mcp");
            let mut suffix = 2usize;
            while self.gateway.settings.find(&candidate).is_ok() {
                candidate = format!("{base}-{suffix}");
                suffix += 1;
            }
            server.name = candidate;
        }
        if headless && !server.args.iter().any(|arg| arg == "--headless") {
            server.args.push("--headless".into());
        }
        self.gateway_task(Task::Put(None, Box::new(Record::new(server))), cx);
    }

    pub(super) fn gateway_toggle_enabled(&mut self, record: Record, cx: &mut Context<Self>) {
        if !self.gateway.settings.trusted(&record) {
            return;
        }
        let mut next = record.clone();
        next.server.enabled = !next.server.enabled;
        self.gateway_task(Task::Put(Some(record), Box::new(next)), cx);
    }

    pub(super) fn gateway_toggle_headless(&mut self, record: Record, cx: &mut Context<Self>) {
        if !self.gateway.settings.trusted(&record) || record.server.command.is_none() {
            return;
        }
        let mut next = record.clone();
        if next.server.args.iter().any(|arg| arg == "--headless") {
            next.server.args.retain(|arg| arg != "--headless");
        } else {
            next.server.args.push("--headless".into());
        }
        self.gateway_task(Task::Put(Some(record), Box::new(next)), cx);
    }

    pub(super) fn gateway_probe(&mut self, record: Record, cx: &mut Context<Self>) {
        self.gateway_task(Task::Probe(record), cx);
    }

    pub(super) fn gateway_request_remove(&mut self, record: Record, cx: &mut Context<Self>) {
        if self.gateway.confirm.as_ref() == Some(&record) {
            let mut deleted = record.clone();
            deleted.deleted = true;
            self.gateway.confirm = None;
            self.gateway_task(Task::Put(Some(record), Box::new(deleted)), cx);
        } else {
            self.gateway.confirm = Some(record);
            cx.notify();
        }
    }

    pub(super) fn gateway_open_in_mcp(
        &mut self,
        record: Record,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_section(super::Section::Mcp, window, cx);
        self.fill_gateway(Some(record.clone()), record.server, None, cx);
    }

    pub(super) fn gateway_task(&mut self, task: Task, cx: &mut Context<Self>) {
        if self.gateway.busy || !self.reads_provider_credentials(cx) {
            return;
        }
        let reset = matches!(&task, Task::Put(..) | Task::Secret(..));
        self.gateway.busy = true;
        self.gateway.error = None;
        self.gateway.status = Some(match task {
            Task::Load | Task::Import => fl!("settings-mcp-loading"),
            Task::Probe(_) => fl!("settings-mcp-testing"),
            Task::Login(_) => fl!("settings-mcp-authorizing"),
            _ => fl!("settings-mcp-saving"),
        });
        let cancel = Arc::new(AtomicBool::new(false));
        if matches!(task, Task::Login(_) | Task::Accept(_)) {
            self.gateway.cancel = Some(cancel.clone());
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut browser_review = None;
            let result = async {
                let task = if let Task::Accept(item) = task {
                    let proposal = item.clone();
                    let outcome = cx
                        .background_executor()
                        .spawn(async move {
                            let c = Config::local()?;
                            proposal.accept(&c)
                        })
                        .await?;
                    if let Some(record) = outcome {
                        browser_review = Some(item);
                        Task::Login(record)
                    } else {
                        Task::Load
                    }
                } else {
                    task
                };
                if let Task::Login(r) = task {
                    let phone = browser_review.clone();
                    let record = r.clone();
                    let (config, pending) = cx
                        .background_executor()
                        .spawn(async move {
                            let config = Config::local()?;
                            let pending = config.start_sign_in(&record)?;
                            if let Some(item) = phone {
                                item.report(&config, Stage::Browser);
                            }
                            Ok::<_, Error>((config, pending))
                        })
                        .await?;
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Error::Invalid);
                    }
                    let _ = this.update(cx, |view, cx| {
                        view.gateway.status = Some(fl!("settings-mcp-browser"));
                        cx.notify();
                    });
                    cx.update(|cx| cx.open_url(pending.authorize_url()));
                    cx.background_executor()
                        .spawn(async move {
                            config
                                .finish_sign_in(&r, pending, || cancel.load(Ordering::Relaxed))?;
                            load(Task::Load)
                        })
                        .await
                } else {
                    cx.background_executor()
                        .spawn(async move { load(task) })
                        .await
                }
            }
            .await;
            if let Some(item) = browser_review {
                let stage = if result.is_ok() {
                    Stage::Completed
                } else {
                    Stage::Failed
                };
                cx.background_executor()
                    .spawn(async move {
                        if let Ok(c) = Config::local() {
                            item.report(&c, stage)
                        }
                    })
                    .await;
            }
            let _ = this.update(cx, |view, cx| {
                let state = &mut view.gateway;
                state.busy = false;
                state.cancel = None;
                state.status = None;
                match result {
                    Ok(data) => {
                        state.phone = data.phone;
                        state.settings = data.settings;
                        state.npx_available = Some(data.npx_available);
                        state.error = data.store_error;
                        if state.settings.sync && state.settings.member.is_empty() {
                            state.status = Some(fl!("settings-mcp-sync-pending"));
                        }
                        if let Some((name, count)) = data.count {
                            state.status = Some(format!(
                                "{name} · {}",
                                fl!("settings-mcp-tool-count", count = count.to_string())
                            ));
                        }
                        state.signed = data.signed;
                        state.connections = data.connections;
                        if let Some(imports) = data.imports {
                            if imports.is_empty() {
                                state.status = Some(fl!("settings-mcp-no-import"));
                            }
                            state.imports = imports;
                        }
                        if let Some(text) = data.copy {
                            crate::window::clipboard::write::write_item(
                                ClipboardItem::new_string(text),
                                cx,
                            );
                            state.status = Some(fl!("settings-mcp-copied"));
                        }
                        if reset {
                            view.fill_gateway(
                                None,
                                Server {
                                    auth: Auth::Oauth,
                                    ..Server::default()
                                },
                                None,
                                cx,
                            );
                        }
                    }
                    Err(e) => state.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn fill_gateway(
        &mut self,
        editing: Option<Record>,
        server: Server,
        preset: Option<Preset>,
        cx: &mut Context<Self>,
    ) {
        let options = server
            .header
            .or(server.client_id)
            .unwrap_or_else(|| server.secret_env.join(","));
        let args = if server.args.is_empty() {
            String::new()
        } else {
            serde_json::to_string(&server.args).unwrap_or_default()
        };
        let values = [
            server.name,
            server.url.or(server.command).unwrap_or_default(),
            args,
            server.agents.into_iter().collect::<Vec<_>>().join(","),
            server.tools.into_iter().collect::<Vec<_>>().join(","),
            options,
            String::new(),
        ];
        for (field, value) in self.gateway.fields.iter().zip(values) {
            field.update(cx, |input, cx| input.set_text_quiet(&value, cx));
        }
        self.gateway.editing = editing;
        self.gateway.selected_preset = preset;
        self.gateway.auth = server.auth;
        self.gateway.workspace = server.workspace;
        self.gateway.error = None;
        cx.notify()
    }

    pub(super) fn gateway_server(&self, cx: &App) -> Option<Server> {
        let state = &self.gateway;
        let text = |i: usize| state.fields[i].read(cx).text().trim().to_owned();
        let list = |i| {
            text(i)
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let target = text(1);
        let http = target.contains("://");
        let mut s = Server {
            name: text(0),
            auth: if http { state.auth } else { Auth::None },
            enabled: state.editing.as_ref().is_none_or(|r| r.server.enabled),
            agents: list(3).into_iter().collect(),
            tools: list(4).into_iter().collect(),
            ..Server::default()
        };
        if http {
            s.url = Some(target);
            if s.auth == Auth::Header {
                s.header = Some(text(5))
            }
            if s.auth == Auth::Oauth && !text(5).is_empty() {
                s.client_id = Some(text(5))
            }
        } else {
            s.command = Some(target);
            s.workspace = state.workspace;
            s.secret_env = list(5);
            if let Some(r) = &state.editing {
                s.env = r.server.env.clone();
            }
            if !text(2).is_empty() {
                s.args = serde_json::from_str(&text(2)).ok()?;
            }
        }
        Some(s)
    }

    pub(super) fn gateway_save(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.gateway_server(cx) else {
            self.gateway.error = Some(fl!("settings-mcp-args"));
            cx.notify();
            return;
        };
        let old = self.gateway.editing.clone();
        let mut next = old.clone().unwrap_or_else(|| Record::new(s.clone()));
        next.server = s;
        self.gateway_task(Task::Put(old, Box::new(next)), cx);
    }
}
