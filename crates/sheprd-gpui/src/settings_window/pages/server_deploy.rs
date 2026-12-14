//! Settings > Remote control > Deploy Server: one-click deployment of a full,
//! persistent Sheprd server (`herdr-core` + `sheprd-acp` + `sheprd-remote-control`)
//! plus its own private `sheprd-relay` on beefy DigitalOcean droplets (up to the
//! largest SKUs), with live named steps and automatic desktop + relay registration.
// i18n: migrated

mod render;

use super::SettingsWindow;
use crate::{
    config::remote::{Edit, Relay},
    i18n::fl,
    remote::{nearby::desktop, relay_token},
    search_input::SearchInput,
    settings_window::Section,
};
use gpui::{prelude::*, *};
use sheprd_remote::server_deploy::{
    self, AccountCatalog, Client, ClientEnrollment, CodingAgent, DeployRequest, DeployStep,
    DeployedServer, DropletRegion, DropletSize, DropletSummary, OAuthClient, ServerPreset,
    StoredAuth, default_regions, default_server_name, resolve_size_for_region, sizes_for_region,
};
use sheprd_remote_control::control::desktop::DesktopEnrolled;
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const DO_TOKENS_URL: &str = "https://cloud.digitalocean.com/account/api/tokens";
const STEP_POLL: Duration = Duration::from_millis(300);

/// Persistent state of the Deploy Server page while Settings is open.
pub(in crate::settings_window) struct ServerDeployState {
    pub(super) token_input: Option<Entity<SearchInput>>,
    pub(super) name_input: Option<Entity<SearchInput>>,
    pub(super) domain_input: Option<Entity<SearchInput>>,
    pub(super) token_saved: bool,
    pub(super) signed_in_oauth: bool,
    pub(super) active_bearer: Option<String>,
    pub(super) signing_in_cancel: Option<Arc<AtomicBool>>,
    pub(super) sign_in_generation: u64,
    pub(super) show_token_fallback: bool,
    pub(super) token_loaded: bool,
    pub(super) loading_catalog: bool,
    pub(super) catalog: AccountCatalog,
    pub(super) selected_size: String,
    pub(super) show_all_sizes: bool,
    pub(super) region: String,
    pub(super) agents: HashSet<CodingAgent>,
    pub(super) add_relay_to_desktop: bool,
    pub(super) error: Option<String>,
    pub(super) deploying: Option<ActiveDeploy>,
    pub(super) deploy_generation: u64,
    pub(super) last_deployed: Option<CompletedDeploy>,
    pub(super) confirming_destroy: Option<u64>,
    pub(super) destroying: HashSet<u64>,
}

pub(super) struct ActiveDeploy {
    pub(super) started: Instant,
    pub(super) step: Arc<Mutex<DeployStep>>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) task: Task<()>,
}

#[derive(Clone, Debug)]
pub(super) struct CompletedDeploy {
    pub(super) name: String,
    pub(super) ip: String,
    pub(super) relay_url: String,
    pub(super) desktop_saved: bool,
}

impl Default for ServerDeployState {
    fn default() -> Self {
        let mut agents = HashSet::new();
        agents.insert(CodingAgent::Claude);
        agents.insert(CodingAgent::Codex);
        Self {
            token_input: None,
            name_input: None,
            domain_input: None,
            token_saved: false,
            signed_in_oauth: false,
            active_bearer: None,
            signing_in_cancel: None,
            sign_in_generation: 0,
            show_token_fallback: false,
            token_loaded: false,
            loading_catalog: false,
            catalog: AccountCatalog {
                regions: default_regions(),
                ..AccountCatalog::default()
            },
            selected_size: ServerPreset::Fast.slug().to_owned(),
            show_all_sizes: false,
            region: "nyc3".to_owned(),
            agents,
            add_relay_to_desktop: true,
            error: None,
            deploying: None,
            deploy_generation: 0,
            last_deployed: None,
            confirming_destroy: None,
            destroying: HashSet::new(),
        }
    }
}

/// Opens Settings directly at the Deploy Server page.
pub(crate) fn open(source: WeakEntity<crate::SheprdWindow>, cx: &mut App) {
    crate::settings_window::open(source, cx);
    crate::settings_window::open::once_open(
        |view, window, cx| {
            view.select_section(Section::ServerDeploy, window, cx);
        },
        cx,
    );
}

impl SettingsWindow {
    pub(in crate::settings_window) fn refresh_server_deploy_appearance(
        &self,
        cx: &mut Context<Self>,
    ) {
        let sd = &self.remote.server_deploy;
        for input in [&sd.token_input, &sd.name_input, &sd.domain_input]
            .into_iter()
            .flatten()
        {
            input.update(cx, |input, cx| {
                input.set_appearance(self.config.ui.clone(), self.theme.clone(), cx);
            });
        }
    }

    /// Initializes inputs and loads any saved DigitalOcean token + account
    /// catalog off the UI thread when entering `Section::ServerDeploy`.
    pub(in crate::settings_window) fn open_server_deploy(&mut self, cx: &mut Context<Self>) {
        self.ensure_server_deploy_inputs(cx);
        if self.remote.server_deploy.token_loaded {
            return;
        }
        self.remote.server_deploy.token_loaded = true;
        self.remote.server_deploy.loading_catalog = true;
        cx.notify();

        let loaded = cx.background_executor().spawn(async move {
            let resolved = server_deploy::resolve_bearer_token(&OAuthClient::default())
                .ok()
                .flatten();
            let catalog = resolved
                .as_ref()
                .map(|(_, tok)| Client::default().fetch_catalog(tok));
            (resolved, catalog)
        });
        cx.spawn(async move |this, cx| {
            let (resolved, catalog) = loaded.await;
            let _ = this.update(cx, |this, cx| {
                let sd = &mut this.remote.server_deploy;
                sd.loading_catalog = false;
                if let Some((auth, bearer)) = resolved {
                    sd.token_saved = true;
                    sd.signed_in_oauth = auth.is_oauth();
                    sd.active_bearer = Some(bearer.clone());
                    if !auth.is_oauth()
                        && let Some(input) = &sd.token_input
                    {
                        input.update(cx, |input, cx| input.set_text_at(&bearer, 0, cx));
                    }
                }
                if let Some(result) = catalog {
                    this.apply_server_deploy_catalog(result, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ensure_server_deploy_inputs(&mut self, cx: &mut Context<Self>) {
        let ui_cfg = self.config.ui.clone();
        let theme = self.theme.clone();
        if self.remote.server_deploy.token_input.is_none() {
            let input = cx.new(SearchInput::new);
            let ui_c = ui_cfg.clone();
            let th_c = theme.clone();
            input.update(cx, |input, cx| {
                input.set_appearance(ui_c, th_c, cx);
                input.set_placeholder(&fl!("server-deploy-token-placeholder"), cx);
                input.set_masked(true, cx);
            });
            self.remote.server_deploy.token_input = Some(input);
        }
        if self.remote.server_deploy.name_input.is_none() {
            let suggested = default_server_name(&self.remote.server_deploy.region)
                .unwrap_or_else(|_| "sheprd-nyc3-box".to_owned());
            let input = cx.new(SearchInput::new);
            let ui_c = ui_cfg.clone();
            let th_c = theme.clone();
            input.update(cx, |input, cx| {
                input.set_appearance(ui_c, th_c, cx);
                input.set_placeholder(&fl!("server-deploy-name-placeholder"), cx);
                input.set_text_at(&suggested, 0, cx);
            });
            self.remote.server_deploy.name_input = Some(input);
        }
        if self.remote.server_deploy.domain_input.is_none() {
            let input = cx.new(SearchInput::new);
            input.update(cx, |input, cx| {
                input.set_appearance(ui_cfg, theme, cx);
                input.set_placeholder(&fl!("server-deploy-domain-placeholder"), cx);
            });
            self.remote.server_deploy.domain_input = Some(input);
        }
    }

    pub(super) fn sign_in_digitalocean(&mut self, cx: &mut Context<Self>) {
        if self.remote.server_deploy.signing_in_cancel.is_some() {
            return;
        }
        self.remote.server_deploy.sign_in_generation =
            self.remote.server_deploy.sign_in_generation.wrapping_add(1);
        let attempt = self.remote.server_deploy.sign_in_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote.server_deploy.signing_in_cancel = Some(Arc::clone(&cancel));
        self.remote.server_deploy.error = None;
        cx.notify();

        let begin = cx
            .background_executor()
            .spawn(async move { OAuthClient::default().begin_loopback() });
        cx.spawn(async move |this, cx| match begin.await {
            Ok(pending) => {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let auth_url = pending.url.clone();
                cx.update(|cx| cx.open_url(&auth_url));
                let cancel_flag = Arc::clone(&cancel);
                let finished = cx.background_executor().spawn(async move {
                    let tokens = pending.finish(|| cancel_flag.load(Ordering::Acquire))?;
                    if cancel_flag.load(Ordering::Acquire) {
                        return Err(server_deploy::Error::Cancelled);
                    }
                    let stored = StoredAuth::OAuth(tokens.clone());
                    server_deploy::save_auth(Some(&stored)).map_err(|e| {
                        server_deploy::Error::OAuth(fl!(
                            "server-deploy-error-save-credentials",
                            error = e.to_string()
                        ))
                    })?;
                    let catalog = Client::default().fetch_catalog(&tokens.access_token);
                    if cancel_flag.load(Ordering::Acquire) {
                        return Err(server_deploy::Error::Cancelled);
                    }
                    Ok::<(String, server_deploy::Result<AccountCatalog>), server_deploy::Error>((
                        tokens.access_token,
                        catalog,
                    ))
                });
                let result = finished.await;
                let _ = this.update(cx, |this, cx| {
                    if this.remote.server_deploy.sign_in_generation != attempt
                        || cancel.load(Ordering::Acquire)
                    {
                        return;
                    }
                    this.remote.server_deploy.signing_in_cancel = None;
                    match result {
                        Ok((bearer, catalog)) => {
                            this.remote.server_deploy.token_saved = true;
                            this.remote.server_deploy.signed_in_oauth = true;
                            this.remote.server_deploy.active_bearer = Some(bearer);
                            this.remote.server_deploy.show_token_fallback = false;
                            this.apply_server_deploy_catalog(catalog, cx);
                        }
                        Err(server_deploy::Error::Cancelled) => {}
                        Err(err) => {
                            this.remote.server_deploy.error = Some(err.to_string());
                        }
                    }
                    cx.notify();
                });
            }
            Err(err) => {
                let _ = this.update(cx, |this, cx| {
                    if this.remote.server_deploy.sign_in_generation != attempt
                        || cancel.load(Ordering::Acquire)
                    {
                        return;
                    }
                    this.remote.server_deploy.signing_in_cancel = None;
                    this.remote.server_deploy.error = Some(err.to_string());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn cancel_do_sign_in(&mut self, cx: &mut Context<Self>) {
        self.remote.server_deploy.sign_in_generation =
            self.remote.server_deploy.sign_in_generation.wrapping_add(1);
        if let Some(cancel) = self.remote.server_deploy.signing_in_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        cx.notify();
    }

    pub(super) fn refresh_do_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(fallback) = self.current_do_bearer(cx) else {
            return;
        };
        let account_gen = self.remote.server_deploy.sign_in_generation;
        let signed_in_oauth = self.remote.server_deploy.signed_in_oauth;
        self.remote.server_deploy.error = None;
        self.remote.server_deploy.loading_catalog = true;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let token = resolve_fresh_bearer(signed_in_oauth, fallback)?;
            let catalog = Client::default().fetch_catalog(&token)?;
            Ok::<(String, AccountCatalog), server_deploy::Error>((token, catalog))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.remote.server_deploy.sign_in_generation != account_gen {
                    return;
                }
                this.remote.server_deploy.loading_catalog = false;
                match result {
                    Ok((fresh_token, catalog)) => {
                        this.remote.server_deploy.active_bearer = Some(fresh_token);
                        this.apply_server_deploy_catalog(Ok(catalog), cx);
                    }
                    Err(error) => {
                        this.apply_server_deploy_catalog(Err(error), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn current_do_bearer(&self, cx: &App) -> Option<String> {
        let sd = &self.remote.server_deploy;
        if let Some(bearer) = sd.active_bearer.as_deref().filter(|s| !s.is_empty()) {
            return Some(bearer.to_owned());
        }
        sd.token_input
            .as_ref()
            .map(|i| i.read(cx).text().trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    pub(super) fn save_do_token_and_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.remote.server_deploy.token_input.clone() else {
            return;
        };
        let raw = input.read(cx).text().trim().to_owned();
        if raw.is_empty() {
            self.remote.server_deploy.error = Some(server_deploy::Error::InvalidToken.to_string());
            cx.notify();
            return;
        }
        self.remote.server_deploy.sign_in_generation =
            self.remote.server_deploy.sign_in_generation.wrapping_add(1);
        if let Some(cancel) = self.remote.server_deploy.signing_in_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        let attempt = self.remote.server_deploy.sign_in_generation;
        self.remote.server_deploy.error = None;
        self.remote.server_deploy.loading_catalog = true;
        cx.notify();

        let saved_raw = raw.clone();
        let task = cx.background_executor().spawn(async move {
            let catalog = Client::default().fetch_catalog(&raw)?;
            server_deploy::save_token(Some(&raw)).map_err(|e| {
                server_deploy::Error::OAuth(fl!(
                    "server-deploy-error-save-token",
                    error = e.to_string()
                ))
            })?;
            Ok::<AccountCatalog, server_deploy::Error>(catalog)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.remote.server_deploy.sign_in_generation != attempt {
                    return;
                }
                this.remote.server_deploy.loading_catalog = false;
                if result.is_ok() {
                    this.remote.server_deploy.token_saved = true;
                    this.remote.server_deploy.signed_in_oauth = false;
                    this.remote.server_deploy.active_bearer = Some(saved_raw);
                }
                this.apply_server_deploy_catalog(result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn forget_do_token(&mut self, cx: &mut Context<Self>) {
        self.remote.server_deploy.sign_in_generation =
            self.remote.server_deploy.sign_in_generation.wrapping_add(1);
        if let Some(cancel) = self.remote.server_deploy.signing_in_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        let old_bearer = self.remote.server_deploy.active_bearer.take();
        let was_oauth = self.remote.server_deploy.signed_in_oauth;
        self.remote.server_deploy.token_saved = false;
        self.remote.server_deploy.signed_in_oauth = false;
        self.remote.server_deploy.loading_catalog = false;
        self.remote.server_deploy.error = None;
        self.remote.server_deploy.catalog = AccountCatalog {
            regions: default_regions(),
            ..AccountCatalog::default()
        };
        if let Some(input) = &self.remote.server_deploy.token_input {
            input.update(cx, |input, cx| input.clear(cx));
        }
        cx.background_executor()
            .spawn(async move {
                if was_oauth && let Some(tok) = old_bearer {
                    let _ = OAuthClient::default().revoke(&tok);
                }
                let _ = server_deploy::save_auth(None);
            })
            .detach();
        cx.notify();
    }

    fn apply_server_deploy_catalog(
        &mut self,
        result: server_deploy::Result<AccountCatalog>,
        _cx: &mut Context<Self>,
    ) {
        let sd = &mut self.remote.server_deploy;
        match result {
            Ok(mut catalog) => {
                if catalog.regions.is_empty() {
                    catalog.regions = default_regions();
                }
                if !catalog.regions.iter().any(|r| r.slug == sd.region)
                    && let Some(first) = catalog.regions.first()
                {
                    sd.region = first.slug.clone();
                }
                if let Some(resolved) =
                    resolve_size_for_region(&sd.selected_size, &sd.region, &catalog.sizes)
                {
                    sd.selected_size = resolved;
                }
                sd.catalog = catalog;
                sd.error = None;
            }
            Err(error) => {
                sd.error = Some(error.to_string());
            }
        }
    }

    pub(super) fn select_server_preset(&mut self, preset: ServerPreset, cx: &mut Context<Self>) {
        let sd = &mut self.remote.server_deploy;
        sd.selected_size = resolve_size_for_region(preset.slug(), &sd.region, &sd.catalog.sizes)
            .unwrap_or_else(|| preset.slug().to_owned());
        cx.notify();
    }

    pub(super) fn select_server_region(&mut self, region: String, cx: &mut Context<Self>) {
        let sd = &mut self.remote.server_deploy;
        sd.region = region;
        if let Some(resolved) =
            resolve_size_for_region(&sd.selected_size, &sd.region, &sd.catalog.sizes)
        {
            sd.selected_size = resolved;
        }
        if let Ok(suggested) = default_server_name(&sd.region)
            && let Some(input) = &sd.name_input
        {
            input.update(cx, |input, cx| input.set_text_at(&suggested, 0, cx));
        }
        cx.notify();
    }

    pub(super) fn resolved_server_size(&self) -> (String, Option<&DropletSize>) {
        let sd = &self.remote.server_deploy;
        let slug = resolve_size_for_region(&sd.selected_size, &sd.region, &sd.catalog.sizes)
            .unwrap_or_else(|| sd.selected_size.clone());
        let size = sd.catalog.sizes.iter().find(|s| s.slug == slug);
        (slug, size)
    }

    pub(super) fn upsert_do_droplet(&mut self, droplet: DropletSummary) {
        let list = &mut self.remote.server_deploy.catalog.droplets;
        if let Some(existing) = list.iter_mut().find(|d| d.id == droplet.id) {
            *existing = droplet;
        } else {
            list.insert(0, droplet);
        }
    }

    pub(super) fn start_server_deploy(&mut self, cx: &mut Context<Self>) {
        if self.remote.server_deploy.deploying.is_some() {
            return;
        }
        let Some(token) = self.current_do_bearer(cx) else {
            self.remote.server_deploy.error = Some(server_deploy::Error::InvalidToken.to_string());
            cx.notify();
            return;
        };
        let server_name = self
            .remote
            .server_deploy
            .name_input
            .as_ref()
            .map(|i| i.read(cx).text().trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                default_server_name(&self.remote.server_deploy.region)
                    .unwrap_or_else(|_| "sheprd-server".to_owned())
            });
        let custom_domain = self
            .remote
            .server_deploy
            .domain_input
            .as_ref()
            .map(|i| i.read(cx).text().trim().to_owned())
            .filter(|s| !s.is_empty());

        let region = self.remote.server_deploy.region.clone();
        let size_slug = self.remote.server_deploy.selected_size.clone();
        let ssh_key_ids: Vec<u64> = self
            .remote
            .server_deploy
            .catalog
            .ssh_keys
            .iter()
            .map(|k| k.id)
            .collect();
        let agents: Vec<CodingAgent> = CodingAgent::ALL
            .iter()
            .copied()
            .filter(|a| self.remote.server_deploy.agents.contains(a))
            .collect();
        let live_sizes = self.remote.server_deploy.catalog.sizes.clone();
        let add_relay = self.remote.server_deploy.add_relay_to_desktop;
        let signed_in_oauth = self.remote.server_deploy.signed_in_oauth;

        // Immediate UI acknowledgement before any await or network round trip.
        self.remote.server_deploy.deploy_generation =
            self.remote.server_deploy.deploy_generation.wrapping_add(1);
        let generation = self.remote.server_deploy.deploy_generation;
        let step = Arc::new(Mutex::new(DeployStep::CreatingDroplet));
        let created_droplet: Arc<Mutex<Option<DropletSummary>>> = Arc::new(Mutex::new(None));
        let cancel = Arc::new(AtomicBool::new(false));
        self.remote.server_deploy.error = None;
        self.remote.server_deploy.last_deployed = None;

        let step_bg = Arc::clone(&step);
        let created_bg = Arc::clone(&created_droplet);
        let cancel_bg = Arc::clone(&cancel);
        let work = cx.background_executor().spawn(async move {
            let token = resolve_fresh_bearer(signed_in_oauth, token)?;
            if !signed_in_oauth {
                let _ = server_deploy::save_token(Some(&token));
            }
            let fresh_token = token.clone();
            let enrollment = desktop::keys().ok().map(|keys| {
                let host = crate::remote::nearby::host_name();
                ClientEnrollment::Desktop {
                    name: host,
                    dial: keys.dial,
                    tunnel: keys.tunnel,
                    ssh_key: keys.ssh_key,
                }
            });
            let request = DeployRequest {
                token,
                server_name,
                region,
                size_slug,
                custom_domain,
                ssh_key_ids,
                enrollment,
                agents,
                live_sizes,
            };
            let deployed =
                server_deploy::deploy_server(&Client::default(), &request, &cancel_bg, |next| {
                    if let Some(droplet) = next.droplet()
                        && let Ok(mut guard) = created_bg.lock()
                    {
                        *guard = Some(droplet.clone());
                    }
                    if let Ok(mut guard) = step_bg.lock() {
                        *guard = next;
                    }
                })?;

            // Save desktop SSH-over-relay record + SavedHost if desktop enrollment succeeded.
            let mut desktop_saved = false;
            if let Some(raw_desktop) = &deployed.bootstrap.desktop
                && let Ok(enrolled) = serde_json::from_value::<DesktopEnrolled>(raw_desktop.clone())
                && let Ok(saved) = desktop::save_enrolled(&enrolled)
            {
                let host = sheprd_client::SavedHost {
                    id: uuid::Uuid::new_v4().simple().to_string(),
                    label: saved.label,
                    target: saved.target,
                    session: "default".to_owned(),
                    enabled: true,
                };
                if sheprd_client::store_saved_host(false, &host).is_ok() {
                    desktop_saved = true;
                }
            }
            if add_relay
                && let Ok(parsed_token) = relay_token::ListenToken::parse(&deployed.listen_token)
            {
                let _ = relay_token::save(&deployed.relay_url, Some(parsed_token));
            }
            Ok::<(String, DeployedServer, bool), server_deploy::Error>((
                fresh_token,
                deployed,
                desktop_saved,
            ))
        });

        let created_tick = Arc::clone(&created_droplet);
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STEP_POLL).await;
                let keep = this
                    .update(cx, |this, cx| {
                        let active = this.remote.server_deploy.deploy_generation == generation
                            && this.remote.server_deploy.deploying.is_some();
                        if active {
                            if let Ok(guard) = created_tick.lock()
                                && let Some(droplet) = guard.as_ref()
                            {
                                this.upsert_do_droplet(droplet.clone());
                            }
                            cx.notify();
                        }
                        active
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        });
        let created_done = Arc::clone(&created_droplet);
        let task = cx.spawn(async move |this, cx| {
            let outcome = work.await;
            drop(ticker);
            let _ = this.update(cx, |this, cx| {
                let is_current = this.remote.server_deploy.deploy_generation == generation;
                match outcome {
                    Ok((fresh_token, deployed, desktop_saved)) => {
                        this.remote.server_deploy.active_bearer = Some(fresh_token);
                        this.upsert_do_droplet(deployed.droplet.clone());
                        if !is_current {
                            cx.notify();
                            return;
                        }
                        this.remote.server_deploy.deploying = None;
                        this.remote.server_deploy.token_saved = true;
                        if add_relay
                            && let Ok(addr) =
                                crate::config::remote::relay_address(&deployed.relay_url)
                        {
                            let mut relays = this.config.remote.relays().to_vec();
                            if !relays.iter().any(|r| r.endpoint == addr) {
                                relays.push(Relay::from(addr));
                                this.save_remote(Edit::Relays(relays), cx);
                            }
                        }
                        this.remote.server_deploy.last_deployed = Some(CompletedDeploy {
                            name: deployed.droplet.name.clone(),
                            ip: deployed.ip,
                            relay_url: deployed.relay_url,
                            desktop_saved,
                        });
                        this.remote.server_deploy.error = None;
                    }
                    Err(server_deploy::Error::Cancelled) => {
                        if let Ok(guard) = created_done.lock()
                            && let Some(droplet) = guard.as_ref()
                        {
                            this.remote
                                .server_deploy
                                .catalog
                                .droplets
                                .retain(|d| d.id != droplet.id);
                        }
                        if is_current {
                            this.remote.server_deploy.deploying = None;
                            this.remote.server_deploy.error = None;
                        }
                    }
                    Err(error) => {
                        if let Ok(guard) = created_done.lock()
                            && let Some(droplet) = guard.as_ref()
                        {
                            this.upsert_do_droplet(droplet.clone());
                        }
                        if is_current {
                            this.remote.server_deploy.deploying = None;
                            this.remote.server_deploy.error = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            });
        });

        self.remote.server_deploy.deploying = Some(ActiveDeploy {
            started: Instant::now(),
            step,
            cancel,
            task,
        });
        cx.notify();
    }

    pub(super) fn cancel_server_deploy(&mut self, cx: &mut Context<Self>) {
        self.remote.server_deploy.deploy_generation =
            self.remote.server_deploy.deploy_generation.wrapping_add(1);
        if let Some(active) = self.remote.server_deploy.deploying.take() {
            active.cancel.store(true, Ordering::Release);
            // Let the background worker finish destroying any created droplet
            // and removing it from the list without blocking a fresh retry.
            active.task.detach();
        }
        cx.notify();
    }

    pub(super) fn destroy_do_droplet(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(fallback) = self.current_do_bearer(cx) else {
            return;
        };
        let account_gen = self.remote.server_deploy.sign_in_generation;
        let signed_in_oauth = self.remote.server_deploy.signed_in_oauth;
        self.remote.server_deploy.confirming_destroy = None;
        self.remote.server_deploy.destroying.insert(id);
        cx.notify();

        let task = cx.background_executor().spawn(async move {
            let token = resolve_fresh_bearer(signed_in_oauth, fallback)?;
            Client::default().destroy_droplet(&token, id)?;
            Ok::<String, server_deploy::Error>(token)
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                this.remote.server_deploy.destroying.remove(&id);
                if this.remote.server_deploy.sign_in_generation != account_gen {
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok(fresh_token) => {
                        this.remote.server_deploy.active_bearer = Some(fresh_token);
                        this.remote
                            .server_deploy
                            .catalog
                            .droplets
                            .retain(|d| d.id != id);
                    }
                    Err(error) => {
                        this.remote.server_deploy.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn available_server_sizes(&self) -> Vec<DropletSize> {
        let sd = &self.remote.server_deploy;
        let live = sizes_for_region(&sd.catalog.sizes, &sd.region);
        if live.is_empty() {
            ServerPreset::ALL
                .iter()
                .map(|p| p.fallback_size())
                .collect()
        } else {
            live
        }
    }

    pub(super) fn available_server_regions(&self) -> Vec<DropletRegion> {
        let regions = &self.remote.server_deploy.catalog.regions;
        if regions.is_empty() {
            default_regions()
        } else {
            regions.clone()
        }
    }
}

fn resolve_fresh_bearer(signed_in_oauth: bool, fallback: String) -> server_deploy::Result<String> {
    if signed_in_oauth {
        let resolved = server_deploy::resolve_bearer_token(&OAuthClient::default())
            .map_err(|err| server_deploy::Error::OAuth(err.to_string()))?;
        if let Some((_, token)) = resolved {
            return Ok(token);
        }
        return Err(server_deploy::Error::Auth);
    }
    Ok(fallback)
}
