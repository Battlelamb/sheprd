//! Independent native preferences window. Disk work never owns a window or a socket.
// i18n: migrated
mod appearance;
mod catalog;
#[cfg(feature = "cloud")]
mod cloud_devices;
pub(crate) mod guidance;
#[cfg(feature = "cloud")]
// Add Device records the request instead in unit tests.
#[cfg_attr(test, allow(dead_code, unused_imports))]
pub(crate) use cloud_devices::open as open_cloud;
mod controls;
#[cfg(feature = "mcp")]
mod gateway;
mod inputs;
#[cfg(any(windows, target_os = "linux"))]
mod launch_at_login;
mod layouts;
mod navigation;
mod open;
mod pages;
mod providers;
pub(crate) use providers::ProviderTab;
// The title bar records the request instead in unit tests.
#[cfg_attr(test, allow(unused_imports))]
pub(crate) use providers::open as open_providers;
pub(crate) use layouts::{apply_loaded_layout, layout_load_revision};
pub(crate) use open::open;
#[cfg(test)]
use open::open_with;
use open::{SettingsWindowHandle, open_now};
pub(crate) use pages::fleet::{Pending as FleetPending, open as open_fleet};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use pages::machines::{
    Deletion as MachineDeletion, offer_new as offer_new_machine, open as open_machines,
};
pub(crate) use pages::remote_control::{offer_linked_relay, open as open_remote};
pub(crate) use pages::server_deploy::open as open_server_deploy;
pub(crate) use pages::text_shortcuts::open as open_text_shortcuts;
// `sheprd secret open [NAME]` calls it through the control handler.
#[allow(unused_imports)]
pub(crate) use pages::vault::open as open_vault;
pub(crate) use pages::voice::open as open_voice;
#[cfg(all(feature = "integration-test", target_os = "macos"))]
mod native;
mod persistence;
mod preview;
mod remote_history;
mod render;
mod scrollbar;
mod search;
mod search_controls;
mod section;
use section::{Pane, Section};
mod sidebar;
#[cfg(test)]
use persistence::SizeIo;
use persistence::{Loaded, SaveCompletion};
use sidebar::SidebarIntent;
pub(crate) use sidebar::{apply_loaded_sidebar, sidebar_load_revision};
pub(crate) mod themes;
mod ui;
#[cfg(all(feature = "integration-test", target_os = "macos"))]
pub(crate) use native::{verify_native, verify_native_close};
#[cfg(any(target_os = "linux", test))]
pub(crate) use themes::refresh_system_accent;
pub(crate) use themes::{
    apply_loaded_theme, apply_theme_draft, theme_load_revision, theme_pending,
};

use crate::{
    SheprdWindow,
    config::{Config, Theme, corners, mix},
    direction::Logical,
    fonts::StyledFont,
    herdr_settings,
    i18n::fl,
};
use gpui::{prelude::*, *};

actions!(settings_window, [Close]);

pub(crate) fn key_bindings() -> [KeyBinding; 2] {
    [
        KeyBinding::new(
            if crate::controls::CTRL_SHORTCUTS {
                "ctrl-shift-w"
            } else {
                "cmd-w"
            },
            Close,
            Some("SettingsWindow"),
        ),
        KeyBinding::new("ctrl-w", Close, Some("SettingsWindow")),
    ]
}

struct SettingsWindow {
    caption: crate::caption::Caption,
    _guidance: Option<Subscription>,
    config: Config,
    /// The config as the last successful load read it, which sidebar saves
    /// diff against; previews change only `config`.
    loaded_config: Config,
    theme: Theme,
    shared: Option<herdr_settings::Settings>,
    source: WeakEntity<SheprdWindow>,
    section: Section,
    /// Visited sections for the toolbar's Back and Forward buttons.
    nav_back: Vec<Section>,
    nav_forward: Vec<Section>,
    /// Catalog indices matching the query in `nav_search`; the body shows
    /// them in place of `section` while it is `Some` or a scope filter is active.
    search_results: Option<Vec<usize>>,
    search_filter: search::Filter,
    nav_search: Entity<crate::search_input::SearchInput>,
    themes: themes::ThemeBrowser,
    controls: controls::Controls,
    plugins: controls::plugins::Plugins,
    code: controls::code::CodeSettings,
    px0: controls::px0::Px0Settings,
    chat_env: controls::chat_env::ChatEnvSettings,
    chat_agents: pages::chat::ChatAgentsState,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    machines: pages::machines::MachinesPage,
    remote: pages::remote_control::RemoteSettings,
    fleet: pages::fleet::FleetPage,
    vault: pages::vault::VaultPage,
    voice: pages::voice::VoicePage,
    text_shortcuts: pages::text_shortcuts::TextShortcutsPage,
    #[cfg(feature = "mcp")]
    gateway: gateway::Page,
    providers: providers::ProvidersPage,
    /// The open override dropdown, if any; its list renders inside its button.
    dropdown: Option<ui::Dropdown>,
    /// The number field being typed into, if any.
    number_edit: Option<ui::NumberEdit>,
    /// A slider being dragged, or released and saving, that writes only on
    /// release.
    number_preview: Option<inputs::NumberPreview>,
    /// The colour being typed as hex, if any.
    hex_edit: Option<sidebar::HexEdit>,
    #[cfg(any(windows, target_os = "linux"))]
    launch_at_login: launch_at_login::LaunchAtLogin,
    error: Option<String>,
    status: Option<String>,
    focus: FocusHandle,
    body_scroll: ScrollHandle,
    /// The section list scrolls when the window is too short for it.
    navigation_scroll: ScrollHandle,
    /// Where on a scrollbar's thumb the pointer took hold of it.
    thumb_grab: f32,
    /// The section list's width, dragged by its right edge.
    navigation_width: crate::panel_resize::PanelWidth,
    /// The window's width at its last render, which caps the section list.
    viewport_width: f32,
    loading: bool,
    saving: bool,
    quitting: bool,
    save_completion: Option<std::sync::mpsc::Receiver<SaveCompletion>>,
    _quit: Subscription,
    _search: Subscription,
    new_window_target: Option<sheprd_client::ConnectTarget>,
    #[cfg(test)]
    size_io: Option<SizeIo>,
    _source: Option<Subscription>,
    _appearance: Option<Subscription>,
    _watch: Option<Task<()>>,
    /// The config files as our last save left them, for the watcher to accept
    /// so the save's own write does not trigger a second reload.
    saved_sample: Option<persistence::Sample>,
    /// Enumerating system fonts takes hundreds of milliseconds, so each
    /// Settings window does it once rather than on every load.
    installed_fonts: std::sync::Arc<std::sync::OnceLock<Vec<String>>>,
    load_revision: u64,
    theme_revision: u64,
    theme_intent: Option<themes::ThemeIntent>,
    theme_saving: bool,
    layout_intent: Option<crate::config::LayoutMode>,
    layout_saving: bool,
    sidebar_intent: Option<SidebarIntent>,
    /// The draft a running save is writing.
    sidebar_saving: Option<SidebarIntent>,
    /// A committed draft waiting for the running save to finish.
    sidebar_queued: bool,
    #[cfg(test)]
    layout_io: Option<layouts::LayoutIo>,
    remote_history: remote_history::RemoteHistory,
    /// The provider whose tab Cloud devices shows.
    #[cfg(feature = "cloud")]
    cloud_tab: crate::cloud::CloudProvider,
    /// The main window's finished cloud jobs when the cards last read them.
    #[cfg(feature = "cloud")]
    cloud_jobs_seen: u64,
    /// The cloud jobs' revision last drawn, so a job's progress redraws
    /// Cloud devices without every change to the main window doing so.
    #[cfg(feature = "cloud")]
    cloud_jobs_drawn: u64,
    /// The main window's cloud devices when the cards last read them, so a
    /// device removed from the sidebar leaves Settings too.
    #[cfg(feature = "cloud")]
    cloud_devices_seen: u64,
    #[cfg(feature = "azure")]
    azure_card: Option<cloud_devices::AzureCard>,
    #[cfg(feature = "boat")]
    boat_card: Option<cloud_devices::BoatCard>,
    #[cfg(feature = "boxd")]
    boxd_card: Option<cloud_devices::BoxdCard>,
    #[cfg(feature = "coder")]
    coder_card: Option<cloud_devices::CoderCard>,
    #[cfg(feature = "container")]
    container_card: Option<cloud_devices::ContainerCard>,
    #[cfg(feature = "daytona")]
    daytona_card: Option<cloud_devices::DaytonaCard>,
    #[cfg(feature = "opensandbox")]
    opensandbox_card: Option<cloud_devices::OpenSandboxCard>,
    #[cfg(feature = "railway")]
    railway_card: Option<cloud_devices::RailwayCard>,
    /// Sandbox images, for the cards of providers that hold them.
    #[cfg(any(feature = "container", feature = "daytona"))]
    sandbox_images: cloud_devices::SandboxImages,
    #[cfg(feature = "sprites")]
    sprites_card: Option<cloud_devices::SpritesCard>,
    theme_loading: bool,
    theme_waiting: bool,
    theme_light: bool,
    theme_load_failed: bool,
    closing: Option<AnyWindowHandle>,
    /// True while the footer's "Save now" writes the pending drafts.
    flushing: bool,
    theme_cache: std::collections::VecDeque<(String, Theme)>,
    _theme_guard: Subscription,
    #[cfg(test)]
    theme_io: Option<themes::ThemeIo>,
}

impl SettingsWindow {
    fn new(source: WeakEntity<SheprdWindow>, cx: &mut Context<Self>) -> Self {
        let appearance = cx
            .try_global::<crate::app::InitialAppearance>()
            .cloned()
            .unwrap_or_default();
        let (config, theme, shared) =
            source
                .upgrade()
                .map_or((appearance.config, appearance.theme, None), |source| {
                    let source = source.read(cx);
                    (
                        source.config.clone(),
                        source.theme.clone(),
                        source.settings.shared.clone(),
                    )
                });
        let subscription = source
            .upgrade()
            .map(|source| cx.observe(&source, Self::source_changed));
        let new_window_target = source.upgrade().and_then(|source| {
            source
                .read(cx)
                .endpoints
                .first()
                .map(|endpoint| endpoint.connection.target.clone())
        });
        let quit = cx.on_app_quit(|this, cx| {
            let task = this.shutdown(cx);
            async move {
                if task.await.is_err() {
                    tracing::warn!("Unable to finish queued Settings changes during shutdown");
                }
            }
        });
        // A main window takes the shortcut only once it has read the save.
        crate::inbox::shortcut::observe(cx, |this, cx| {
            if this.section == Section::Notifications {
                cx.notify();
            }
        });
        let nav_search = cx.new(crate::search_input::SearchInput::new);
        nav_search.update(cx, |input, cx| {
            input.set_placeholder_with(|| fl!("settings-search-placeholder"), cx)
        });
        let search_changed = cx.subscribe(
            &nav_search,
            |this, input, _: &crate::search_input::Changed, cx| {
                let query = input.read(cx).text().to_owned();
                this.set_search_query(&query, cx);
            },
        );
        Self {
            caption: Default::default(),
            _guidance: None,
            loaded_config: config.clone(),
            config,
            theme,
            shared,
            source,
            section: Section::General,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            search_results: None,
            search_filter: search::Filter::All,
            _search: search_changed,
            nav_search,
            themes: themes::ThemeBrowser::new(cx),
            controls: controls::Controls::new(cx),
            plugins: controls::plugins::Plugins::new(cx),
            code: Default::default(),
            px0: Default::default(),
            chat_env: Default::default(),
            chat_agents: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            machines: Default::default(),
            remote: Default::default(),
            fleet: Default::default(),
            vault: Default::default(),
            voice: pages::voice::VoicePage::new(cx),
            text_shortcuts: Default::default(),
            #[cfg(feature = "mcp")]
            gateway: Default::default(),
            providers: Default::default(),
            dropdown: None,
            number_edit: None,
            number_preview: None,
            hex_edit: None,
            #[cfg(any(windows, target_os = "linux"))]
            launch_at_login: Default::default(),
            error: appearance.error,
            status: None,
            focus: cx.focus_handle(),
            body_scroll: ScrollHandle::new(),
            navigation_scroll: ScrollHandle::new(),
            thumb_grab: 0.,
            navigation_width: crate::panel_resize::SETTINGS_NAVIGATION,
            viewport_width: 0.,
            loading: false,
            saving: false,
            quitting: false,
            save_completion: None,
            _quit: quit,
            new_window_target,
            #[cfg(test)]
            size_io: None,
            _source: subscription,
            _appearance: None,
            _watch: None,
            saved_sample: None,
            installed_fonts: Default::default(),
            load_revision: 0,
            theme_revision: 0,
            theme_intent: None,
            theme_saving: false,
            layout_intent: None,
            layout_saving: false,
            sidebar_intent: None,
            sidebar_saving: None,
            sidebar_queued: false,
            #[cfg(test)]
            layout_io: None,
            remote_history: Default::default(),
            #[cfg(feature = "cloud")]
            cloud_tab: cloud_devices::first_tab(),
            #[cfg(feature = "cloud")]
            cloud_jobs_seen: 0,
            #[cfg(feature = "cloud")]
            cloud_jobs_drawn: 0,
            #[cfg(feature = "cloud")]
            cloud_devices_seen: 0,
            #[cfg(feature = "azure")]
            azure_card: None,
            #[cfg(feature = "boat")]
            boat_card: None,
            #[cfg(feature = "boxd")]
            boxd_card: None,
            #[cfg(feature = "coder")]
            coder_card: None,
            #[cfg(feature = "container")]
            container_card: None,
            #[cfg(feature = "daytona")]
            daytona_card: None,
            #[cfg(feature = "opensandbox")]
            opensandbox_card: None,
            #[cfg(feature = "railway")]
            railway_card: None,
            #[cfg(any(feature = "container", feature = "daytona"))]
            sandbox_images: Default::default(),
            #[cfg(feature = "sprites")]
            sprites_card: None,
            theme_loading: false,
            theme_waiting: false,
            theme_light: false,
            theme_load_failed: false,
            closing: None,
            flushing: false,
            theme_cache: Default::default(),
            // Shared-theme/OS callbacks in main windows also publish here. Fence
            // their prepared, older palette while an explicit choice is live.
            _theme_guard: cx.observe_global::<crate::app::InitialAppearance>(|this, cx| {
                if this.theme_intent.is_some()
                    && cx
                        .try_global::<crate::app::InitialAppearance>()
                        .is_some_and(|appearance| {
                            appearance.config.theme != this.config.theme
                                || appearance.theme != this.theme
                        })
                {
                    this.drive_theme_intent(cx);
                }
                if this.layout_intent.is_some()
                    && cx
                        .try_global::<crate::app::InitialAppearance>()
                        .is_some_and(|appearance| {
                            appearance.config.layout.mode != this.config.layout.mode
                        })
                {
                    this.broadcast_layout(cx);
                }
                if this.sidebar_intent.is_some()
                    && cx
                        .try_global::<crate::app::InitialAppearance>()
                        .is_some_and(|appearance| {
                            SidebarIntent::of(&appearance.config) != SidebarIntent::of(&this.config)
                        })
                {
                    this.broadcast_sidebar(cx);
                }
            }),
            #[cfg(test)]
            theme_io: None,
        }
    }

    fn source_changed(&mut self, source: Entity<SheprdWindow>, cx: &mut Context<Self>) {
        #[cfg(feature = "cloud")]
        self.cloud_source_changed(&source, cx);
        if matches!(
            self.section,
            Section::Integrations | Section::Plugins | Section::Fleet
        ) {
            cx.notify();
        }
        if matches!(self.section, Section::General | Section::Tabs) {
            self.sync_remote_history(false, cx);
        }
        if self.section == Section::Chat {
            self.sync_chat_agents(&source, cx);
        }
    }

    fn retarget_source(&mut self, source: WeakEntity<SheprdWindow>, cx: &mut Context<Self>) {
        if source.entity_id() == self.source.entity_id()
            || self
                .source
                .upgrade()
                .is_some_and(|source| source.read(cx).integrations.busy)
        {
            return;
        }
        let Some(owner) = source.upgrade() else {
            return;
        };
        self._source = Some(cx.observe(&owner, Self::source_changed));
        self.source = source;
        self._guidance = None;
        self.new_window_target = owner
            .read(cx)
            .endpoints
            .first()
            .map(|endpoint| endpoint.connection.target.clone());
        if self.section == Section::Integrations {
            owner.update(cx, |source, cx| source.load_integrations(cx));
        }
        if matches!(self.section, Section::General | Section::Tabs) {
            self.sync_remote_history(false, cx);
        }
        if self.section == Section::Chat {
            self.sync_chat_agents(&owner, cx);
        }
        cx.notify();
    }

    pub(super) fn busy(&self) -> bool {
        self.loading || self.saving || self.quitting
    }

    pub(super) fn theme_dirty(&self) -> bool {
        self.theme_intent.is_some()
    }

    /// Starts the writes the footer's "Save now" stands for; completions chain
    /// theme, then layout, then sidebar, through `finish_flush`.
    fn save_pending_drafts(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.theme_load_failed = false;
        self.flushing = true;
        self.finish_flush(cx);
    }

    fn finish_flush(&mut self, cx: &mut Context<Self>) {
        if !self.flushing {
            return;
        }
        if self.closing.is_some() {
            // Closing writes the same drafts and removes the window itself.
            self.flushing = false;
            return;
        }
        if self.busy() {
            return;
        }
        if self.theme_dirty() {
            self.drive_theme_intent(cx);
        } else if self.layout_intent.is_some() {
            self.save_layout_draft(cx);
        } else if self.sidebar_dirty() {
            self.save_sidebar_draft(cx);
        } else {
            self.flushing = false;
            self.status = None;
            cx.notify();
        }
    }

    /// Shared entry point for the native titlebar and keyboard close actions.
    pub(super) fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.hover_theme(None, cx);
        if self.closing.is_some() {
            return false;
        }
        if !self.finish_number_edit(true, cx) || !self.finish_hex_edit(true, cx) {
            return false;
        }
        if !self.finish_code_edit(true, cx) {
            self.finish_code_edit(false, cx);
        }
        self.dropdown = None;
        if !self.theme_dirty()
            && self.layout_intent.is_none()
            && !self.sidebar_dirty()
            && !self.busy()
        {
            return true;
        }
        self.closing = Some(window.window_handle());
        self.status = Some(fl!("settings-finishing"));
        self.theme_load_failed = false;
        self.drive_theme_intent(cx);
        false
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.should_close(window, cx) {
            window.remove_window();
        }
    }

    fn finish_close(&mut self, cx: &mut Context<Self>) {
        self.finish_flush(cx);
        if self.sidebar_queued && self.closing.is_none() && !self.busy() {
            self.save_sidebar_draft(cx);
        }
        if self.remote.pins_pending && self.closing.is_none() && !self.busy() {
            self.follow_public_pins(cx);
        }
        if !self.busy() && !self.theme_dirty() && self.closing.is_some() {
            if self.layout_intent.is_some() {
                self.save_layout_draft(cx);
                return;
            }
            if self.sidebar_dirty() {
                self.save_sidebar_draft(cx);
                return;
            }
        }
        if !self.busy()
            && !self.theme_dirty()
            && self.layout_intent.is_none()
            && !self.sidebar_dirty()
            && let Some(handle) = self.closing.take()
        {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    fn additional_window_target(&self, cx: &App) -> Option<sheprd_client::ConnectTarget> {
        self.source
            .upgrade()
            .and_then(|source| {
                source
                    .read(cx)
                    .endpoints
                    .first()
                    .map(|endpoint| endpoint.connection.target.clone())
            })
            .or_else(|| self.new_window_target.clone())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
