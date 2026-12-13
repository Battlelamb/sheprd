//! MCP gateway preferences. All store, process and network work runs off the UI thread.
use super::{
    SettingsWindow,
    providers::{action_row, clickable_button, feedback_banner, labeled_input, provider_input},
    ui,
};
use crate::{
    cli::control::McpClient, control::protocol::app::McpAction, i18n::fl, search_input::SearchInput,
};
use gpui::{prelude::*, *};
use secrecy::SecretString;
use sheprd_mcp::gateway::review::{Action as ReviewAction, Change as ReviewChange, Review, Stage};
use sheprd_mcp::gateway::{Auth, Config, Error, Record, Server, Settings};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(super) struct Page {
    phone: Option<Review>,
    settings: Settings,
    signed: Vec<String>,
    connections: sheprd_mcp::gateway::Connections,
    fields: Vec<Entity<SearchInput>>,
    auth: Auth,
    workspace: bool,
    editing: Option<Record>,
    confirm: Option<Record>,
    review: Option<(String, McpAction)>,
    imports: Vec<Server>,
    busy: bool,
    status: Option<String>,
    error: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
}
impl Drop for Page {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed)
        }
    }
}
enum Task {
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
    Ok(Loaded {
        phone: sheprd_mcp::gateway::review::pending(&c).ok().flatten(),
        connections,
        store_error,
        settings,
        signed,
        imports,
        count,
        copy,
    })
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
    fn gateway_task(&mut self, task: Task, cx: &mut Context<Self>) {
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
    fn fill_gateway(&mut self, editing: Option<Record>, server: Server, cx: &mut Context<Self>) {
        let options = server
            .header
            .or(server.client_id)
            .unwrap_or_else(|| server.secret_env.join(","));
        let values = [
            server.name,
            server.url.or(server.command).unwrap_or_default(),
            serde_json::to_string(&server.args).unwrap_or_default(),
            server.agents.into_iter().collect::<Vec<_>>().join(","),
            server.tools.into_iter().collect::<Vec<_>>().join(","),
            options,
            String::new(),
        ];
        for (field, value) in self.gateway.fields.iter().zip(values) {
            field.update(cx, |input, cx| input.set_text_quiet(&value, cx));
        }
        self.gateway.editing = editing;
        self.gateway.auth = server.auth;
        self.gateway.workspace = server.workspace;
        self.gateway.error = None;
        cx.notify()
    }
    fn gateway_server(&self, cx: &Context<Self>) -> Option<Server> {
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
    fn gateway_save(&mut self, cx: &mut Context<Self>) {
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
fn labels() -> [String; 8] {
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
    fn gateway_button(
        &self,
        id: impl Into<SharedString>,
        text: impl Into<SharedString>,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        clickable_button(
            &self.theme,
            id,
            text,
            !self.gateway.busy,
            cx.listener(move |view, _, _, cx| f(view, cx)),
        )
        .into_any_element()
    }
    pub(super) fn render_gateway(&self, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let state = &self.gateway;
        let mut installed = ui::SectionCard::new(theme, &fl!("settings-mcp-installed"))
            .debug_selector(|| "mcp-servers".into());
        if let Some(banner) =
            feedback_banner(theme, state.status.as_deref(), state.error.as_deref())
        {
            installed = installed.child(banner)
        }
        if let Some(cancel) = state.cancel.clone() {
            installed = installed.child(clickable_button(
                theme,
                "mcp-cancel",
                fl!("settings-mcp-cancel"),
                true,
                cx.listener(move |_, _, _, _| cancel.store(true, Ordering::Relaxed)),
            ));
        }
        if let Some(item) = &state.phone {
            let yes = item.clone();
            let no = item.clone();
            let summary = match &item.change {
                ReviewChange::Add { .. } => fl!("settings-mcp-phone-add"),
                ReviewChange::Sync { enabled: true, .. } => fl!("settings-mcp-phone-sync"),
                ReviewChange::Sync { enabled: false, .. } => fl!("settings-mcp-phone-pause"),
                ReviewChange::Update { action, .. } => match action {
                    ReviewAction::Approve => fl!("settings-mcp-phone-approve"),
                    ReviewAction::Share => fl!("settings-mcp-phone-share"),
                    ReviewAction::Login => fl!("settings-mcp-phone-login"),
                    ReviewAction::Access { .. } => fl!("settings-mcp-phone-access"),
                },
            };
            installed = installed
                .child(fl!("settings-mcp-phone-review"))
                .child(summary);
            for line in item.description().lines() {
                // Break long untrusted arguments so the complete command is visible.
                for chunk in line.as_bytes().chunks(64) {
                    installed =
                        installed.child(div().child(String::from_utf8_lossy(chunk).into_owned()));
                }
            }
            installed = installed.child(action_row(vec![
                self.gateway_button(
                    "mcp-phone-no",
                    fl!("settings-mcp-decline"),
                    cx,
                    move |v, c| v.gateway_task(Task::Decline(no.clone()), c),
                ),
                self.gateway_button(
                    "mcp-phone-yes",
                    fl!("settings-mcp-accept"),
                    cx,
                    move |v, c| v.gateway_task(Task::Accept(yes.clone()), c),
                ),
            ]));
        }
        if let Some((name, action)) = &state.review {
            let name = name.clone();
            let action = action.clone();
            let label = match &action {
                McpAction::Add { .. } => fl!("settings-mcp-add"),
                McpAction::Enable => fl!("settings-mcp-enable"),
                McpAction::Disable => fl!("settings-mcp-disable"),
                McpAction::Remove => fl!("settings-mcp-remove"),
                McpAction::SignIn => fl!("settings-mcp-in"),
                McpAction::SignOut => fl!("settings-mcp-out"),
                McpAction::Share => fl!("settings-mcp-share"),
            };
            installed = installed
                .child(fl!("settings-mcp-review"))
                .child(self.gateway_button(
                    "mcp-review",
                    format!("{label} · {name}"),
                    cx,
                    move |view, cx| {
                        view.gateway.review = None;
                        if let McpAction::Add { target, args } = &action {
                            let mut s = Server {
                                name: name.clone(),
                                args: args.clone(),
                                ..Server::default()
                            };
                            if target.contains("://") {
                                s.url = Some(target.clone());
                                s.auth = Auth::Oauth
                            } else {
                                s.command = Some(target.clone())
                            }
                            view.fill_gateway(None, s, cx);
                        } else if let Ok(r) = view.gateway.settings.find(&name).cloned() {
                            // Only a local review of the complete form can approve
                            // a previously unknown execution target.
                            if !view.gateway.settings.trusted(&r) {
                                view.fill_gateway(Some(r.clone()), r.server.clone(), cx);
                                return;
                            }
                            match action {
                                McpAction::Enable | McpAction::Disable | McpAction::Share => {
                                    let mut next = r.clone();
                                    if matches!(action, McpAction::Share) {
                                        next.shared = true;
                                    } else {
                                        next.server.enabled = matches!(action, McpAction::Enable);
                                    }
                                    view.gateway_task(Task::Put(Some(r), Box::new(next)), cx);
                                }
                                McpAction::SignIn if r.server.auth == Auth::Oauth => {
                                    view.gateway_task(Task::Login(r), cx)
                                }
                                McpAction::SignOut => view.gateway_task(Task::Forget(r), cx),
                                McpAction::Remove => {
                                    view.gateway.confirm = Some(r);
                                    cx.notify();
                                }
                                _ => view.fill_gateway(Some(r.clone()), r.server.clone(), cx),
                            }
                        } else {
                            view.gateway.error = Some(Error::Changed.to_string());
                            cx.notify();
                        }
                    },
                ));
        }
        if state.settings.active().next().is_none() {
            installed = installed.child(fl!("settings-mcp-empty"))
        }
        for r in state.settings.active() {
            let server = &r.server;
            let trusted = state.settings.trusted(r);
            let signed = state.signed.contains(&server.name);
            let status = if !trusted {
                fl!("settings-mcp-untrusted")
            } else if !server.enabled {
                fl!("settings-mcp-off")
            } else if !server.requires_secret() {
                fl!("settings-mcp-ready")
            } else if signed {
                fl!("settings-mcp-signed")
            } else if server.auth == Auth::Oauth && r.shared && r.home != state.settings.member {
                fl!("settings-mcp-waiting")
            } else {
                fl!("settings-mcp-needed")
            };
            let mut details = format!("{} · {status}", server.name);
            if let Some(policy) = state.settings.policies.get(&r.id) {
                if !policy.future || !policy.folders.is_empty() {
                    details.push_str(" · ");
                    details.push_str(&fl!("settings-mcp-local-folders"));
                }
                if policy.separate {
                    details.push_str(" · ");
                    details.push_str(&fl!("settings-mcp-separate-sessions"));
                }
            }
            if let Some(count) = state.connections.local.get(&server.name) {
                details.push_str(" · ");
                details.push_str(&fl!("settings-mcp-connected", count = count.to_string()));
            }
            if r.shared
                && let Ok(key) = r.key()
                && let Some(peers) = state.connections.peers.get(&key)
            {
                details.push_str(" · ");
                details.push_str(&fl!("settings-mcp-hosts", hosts = peers.join(", ")));
            }
            let mut buttons = vec![];
            let id = r.id;
            let item = r.clone();
            buttons.push(self.gateway_button(
                format!("mcp-edit-{id}"),
                fl!("settings-mcp-edit"),
                cx,
                move |v, c| v.fill_gateway(Some(item.clone()), item.server.clone(), c),
            ));
            if trusted {
                if server.enabled {
                    let item = r.clone();
                    buttons.push(self.gateway_button(
                        format!("mcp-probe-{id}"),
                        fl!("settings-mcp-probe"),
                        cx,
                        move |v, c| v.gateway_task(Task::Probe(item.clone()), c),
                    ));
                }
                let item = r.clone();
                buttons.push(self.gateway_button(
                    format!("mcp-enable-{id}"),
                    if server.enabled {
                        fl!("settings-mcp-disable")
                    } else {
                        fl!("settings-mcp-enable")
                    },
                    cx,
                    move |v, c| {
                        let mut new = item.clone();
                        new.server.enabled = !new.server.enabled;
                        v.gateway_task(Task::Put(Some(item.clone()), Box::new(new)), c)
                    },
                ));
                if server.auth == Auth::Oauth {
                    let item = r.clone();
                    buttons.push(self.gateway_button(
                        format!("mcp-in-{id}"),
                        if r.shared && r.home != state.settings.member {
                            fl!("settings-mcp-move")
                        } else {
                            fl!("settings-mcp-in")
                        },
                        cx,
                        move |v, c| v.gateway_task(Task::Login(item.clone()), c),
                    ));
                }
                if signed {
                    let item = r.clone();
                    buttons.push(self.gateway_button(
                        format!("mcp-out-{id}"),
                        fl!("settings-mcp-out"),
                        cx,
                        move |v, c| v.gateway_task(Task::Forget(item.clone()), c),
                    ));
                }
                if state.settings.sync && !state.settings.member.is_empty() && !r.shared {
                    let item = r.clone();
                    buttons.push(self.gateway_button(
                        format!("mcp-share-{id}"),
                        fl!("settings-mcp-share"),
                        cx,
                        move |v, c| {
                            let mut new = item.clone();
                            new.shared = true;
                            v.gateway_task(Task::Put(Some(item.clone()), Box::new(new)), c)
                        },
                    ));
                }
            }
            let item = r.clone();
            let confirm = state.confirm.as_ref() == Some(r);
            buttons.push(self.gateway_button(
                format!("mcp-remove-{id}"),
                if confirm {
                    fl!("settings-mcp-confirm")
                } else {
                    fl!("settings-mcp-remove")
                },
                cx,
                move |v, c| {
                    if confirm {
                        let mut deleted = item.clone();
                        deleted.deleted = true;
                        v.gateway.confirm = None;
                        v.gateway_task(Task::Put(Some(item.clone()), Box::new(deleted)), c)
                    } else {
                        v.gateway.confirm = Some(item.clone());
                        c.notify();
                    }
                },
            ));
            installed = installed.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(details)
                    .child(
                        div().text_color(rgb(theme.muted)).child(
                            server
                                .url
                                .clone()
                                .or_else(|| server.command.clone())
                                .unwrap_or_default(),
                        ),
                    )
                    .child(action_row(buttons)),
            );
        }
        installed = installed
            .child(action_row(vec![
                self.gateway_button("mcp-refresh", fl!("settings-mcp-refresh"), cx, |v, c| {
                    v.gateway_task(Task::Load, c)
                }),
                self.gateway_button(
                    "mcp-sync",
                    if state.settings.sync {
                        fl!("settings-mcp-stop")
                    } else {
                        fl!("settings-mcp-sync")
                    },
                    cx,
                    |v, c| v.gateway_task(Task::Sync, c),
                ),
            ]))
            .child(fl!("settings-mcp-sync-note"));
        let mut add = ui::SectionCard::new(theme, &fl!("settings-mcp-add"));
        let mut catalog = Vec::new();
        let mut query = String::new();
        if let Some(search) = state.fields.get(7) {
            query = search.read(cx).text().trim().to_ascii_lowercase();
            add = add.child(labeled_input(
                theme,
                fl!("settings-mcp-search"),
                None,
                search.clone(),
            ));
        }
        for &(name, url) in sheprd_mcp::gateway::RECOMMENDED {
            if !name.to_ascii_lowercase().contains(&query) && !url.contains(&query) {
                continue;
            }
            catalog.push(
                self.gateway_button(format!("mcp-{name}"), name, cx, move |v, c| {
                    v.fill_gateway(
                        None,
                        Server {
                            name: name.to_ascii_lowercase(),
                            auth: Auth::Oauth,
                            url: Some(url.into()),
                            ..Server::default()
                        },
                        c,
                    )
                }),
            );
        }
        catalog.push(
            self.gateway_button("mcp-import", fl!("settings-mcp-import"), cx, |v, c| {
                v.gateway_task(Task::Import, c)
            }),
        );
        for (index, s) in state.imports.iter().cloned().enumerate() {
            if !s.name.to_ascii_lowercase().contains(&query) {
                continue;
            }
            catalog.push(self.gateway_button(
                format!("mcp-import-{index}"),
                s.name.clone(),
                cx,
                move |v, c| v.fill_gateway(None, s.clone(), c),
            ));
        }
        add = add
            .child(fl!("settings-mcp-recommended"))
            .child(action_row(catalog));
        for (field, label) in state.fields.iter().zip(labels()).take(6) {
            add = add.child(labeled_input(theme, label, None, field.clone()));
        }
        if let Some(record) = &state.editing
            && !record.server.env.is_empty()
        {
            add = add.child(format!("env = {:?}", record.server.env));
        }
        let mut auth = vec![];
        for (kind, name) in [
            (Auth::Oauth, "OAuth".to_owned()),
            (Auth::Bearer, fl!("settings-mcp-bearer")),
            (Auth::Header, fl!("settings-mcp-header-auth")),
            (Auth::None, fl!("settings-mcp-no-auth")),
        ] {
            auth.push(self.gateway_button(
                format!("mcp-auth-{name}"),
                if state.auth == kind {
                    format!("✓ {name}")
                } else {
                    name
                },
                cx,
                move |v, c| {
                    v.gateway.auth = kind;
                    c.notify()
                },
            ));
        }
        auth.push(self.gateway_button(
            "mcp-workspace",
            if state.workspace {
                fl!("settings-mcp-home")
            } else {
                fl!("settings-mcp-workspace")
            },
            cx,
            |v, c| {
                v.gateway.workspace = !v.gateway.workspace;
                c.notify()
            },
        ));
        add = add.child(action_row(auth));
        let mut save = vec![
            self.gateway_button(
                "mcp-save",
                if state
                    .editing
                    .as_ref()
                    .is_some_and(|r| !state.settings.trusted(r))
                {
                    fl!("settings-mcp-approve")
                } else {
                    fl!("settings-mcp-save")
                },
                cx,
                Self::gateway_save,
            ),
        ];
        if state.editing.is_some() {
            save.push(
                self.gateway_button("mcp-reset", fl!("settings-mcp-cancel"), cx, |v, c| {
                    v.fill_gateway(
                        None,
                        Server {
                            auth: Auth::Oauth,
                            ..Server::default()
                        },
                        c,
                    )
                }),
            );
        }
        add = add.child(action_row(save));
        if let Some(r) = state.editing.clone().filter(|r| {
            state.settings.trusted(r) && r.server.requires_secret() && r.server.auth != Auth::Oauth
        }) && let Some(secret) = state.fields.get(6)
        {
            add = add
                .child(labeled_input(
                    theme,
                    fl!("settings-mcp-secret"),
                    None,
                    secret.clone(),
                ))
                .child(self.gateway_button(
                    "mcp-token",
                    fl!("settings-mcp-in"),
                    cx,
                    move |v, c| {
                        if v.gateway_server(c).as_ref() != Some(&r.server) {
                            v.gateway.error = Some(Error::Changed.to_string());
                            c.notify();
                            return;
                        }
                        let secret = SecretString::from(
                            v.gateway.fields[6].read(c).text().trim().to_owned(),
                        );
                        v.gateway_task(Task::Secret(r.clone(), secret), c)
                    },
                ));
        }
        let clients = McpClient::ALL
            .iter()
            .copied()
            .map(|client| {
                self.gateway_button(
                    format!("mcp-copy-{}", client.key()),
                    client.key(),
                    cx,
                    move |v, c| v.gateway_task(Task::Copy(client), c),
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(installed)
            .child(add)
            .child(
                ui::SectionCard::new(theme, &fl!("settings-mcp-copy")).child(action_row(clients)),
            )
    }
}
