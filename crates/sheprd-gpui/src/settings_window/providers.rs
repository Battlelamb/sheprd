//! Settings > Providers: unified sign-in and configuration for code hosts and
//! review services (GitHub, GitLab, Azure DevOps, and review services such
//! as Greptile or a self-hosted reviewer).
// i18n: migrated

mod azure_devops;
mod github;
mod gitlab;
#[cfg(feature = "reviews")]
mod reviews;

use super::{SettingsWindow, ui};
use crate::{config::Config, direction::Logical, i18n::fl, search_input::SearchInput};
use gpui::{prelude::*, *};

/// Opens Settings > Providers on `tab`, as the title bar's account asks.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn open(source: WeakEntity<crate::SheprdWindow>, tab: ProviderTab, cx: &mut App) {
    super::open(source, cx);
    super::open::once_open(
        move |view, window, cx| {
            view.providers.tab = tab;
            view.select_section(super::Section::Providers, window, cx);
        },
        cx,
    );
}

/// One provider tab inside Settings > Providers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ProviderTab {
    #[default]
    GitHub,
    GitLab,
    AzureDevOps,
    #[cfg(feature = "reviews")]
    Reviews,
}

impl ProviderTab {
    pub(super) fn visible(config: &Config) -> Vec<Self> {
        #[cfg(feature = "reviews")]
        {
            let mut tabs = vec![Self::GitHub, Self::GitLab, Self::AzureDevOps];
            if config.features.review_services {
                tabs.push(Self::Reviews);
            }
            tabs
        }
        #[cfg(not(feature = "reviews"))]
        {
            let _ = config;
            vec![Self::GitHub, Self::GitLab, Self::AzureDevOps]
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
            Self::AzureDevOps => "azure-devops",
            #[cfg(feature = "reviews")]
            Self::Reviews => "reviews",
        }
    }

    fn label(self) -> String {
        match self {
            Self::GitHub => fl!("settings-providers-tab-github"),
            Self::GitLab => fl!("settings-providers-tab-gitlab"),
            Self::AzureDevOps => fl!("settings-providers-tab-azure"),
            #[cfg(feature = "reviews")]
            Self::Reviews => fl!("settings-providers-tab-reviews"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::GitHub => "icons/github.svg",
            Self::GitLab => "icons/gitlab.svg",
            Self::AzureDevOps => "icons/azure-devops.svg",
            #[cfg(feature = "reviews")]
            Self::Reviews => "icons/sparkles.svg",
        }
    }
}

/// State held by `SettingsWindow` for the Providers page.
#[derive(Default)]
pub(super) struct ProvidersPage {
    tab: ProviderTab,
    github: github::GitHubProvider,
    gitlab: gitlab::GitLabProvider,
    azure_devops: azure_devops::AzureDevOpsProvider,
    #[cfg(feature = "reviews")]
    reviews: reviews::ReviewsProvider,
}

/// Creates a Settings-styled text field for a provider card.
pub(super) fn provider_input(
    placeholder: impl Fn() -> String + 'static,
    text: &str,
    masked: bool,
    config: &Config,
    theme: &crate::config::Theme,
    cx: &mut Context<SettingsWindow>,
) -> Entity<SearchInput> {
    let input = cx.new(SearchInput::new);
    input.update(cx, |input, cx| {
        input.set_appearance(config.ui.clone(), theme.clone(), cx);
        input.set_placeholder_with(placeholder, cx);
        input.set_masked(masked, cx);
        if !text.is_empty() {
            input.set_text_selected(text, cx);
        }
    });
    input
}

/// Renders a labeled text input inside a provider `SectionCard`.
pub(super) fn labeled_input(
    theme: &crate::config::Theme,
    label: String,
    description: Option<String>,
    input: Entity<SearchInput>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme.foreground))
                .child(label),
        )
        .children(description.map(|desc| {
            div()
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(rgb(theme.subtext()))
                .child(desc)
        }))
        .child(
            div()
                .w_full()
                .px(px(8.))
                .py(px(5.))
                .rounded(px(crate::config::corners::CONTROL))
                .border_1()
                .border_color(rgb(theme.active))
                .bg(rgb(theme.background))
                .child(input),
        )
}

/// Renders a status badge ("Connected", "Not connected", etc.): `color` marks
/// the dot, while the label keeps the theme's own text color. Tinted text on a
/// wash of the same tint is unreadable in themes with dark ANSI colors.
pub(in crate::settings_window) fn status_pill(
    theme: &crate::config::Theme,
    text: String,
    color: u32,
) -> Div {
    let ink = rgb(theme.ink(color));
    div()
        .row()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .border_1()
        .border_color(ink.opacity(0.45))
        .bg(ink.opacity(0.12))
        .whitespace_nowrap()
        .text_color(rgb(theme.foreground))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .child(div().flex_none().size(px(6.)).rounded_full().bg(ink))
        .child(text)
}

/// Inline status or error banner inside a provider card.
pub(super) fn feedback_banner(
    theme: &crate::config::Theme,
    message: Option<&str>,
    error: Option<&str>,
) -> Option<Div> {
    if let Some(error) = error {
        return Some(
            div()
                .text_size(px(11.))
                .text_color(rgb(theme.ink(theme.palette[1])))
                .child(error.to_owned()),
        );
    }
    message.map(|message| {
        div()
            .text_size(px(11.))
            .text_color(rgb(theme.ink(theme.palette[2])))
            .child(message.to_owned())
    })
}

impl SettingsWindow {
    /// Headless test windows skip credential I/O so tests never touch the keyring.
    pub(super) fn reads_provider_credentials(&self, cx: &App) -> bool {
        self.source
            .upgrade()
            .is_none_or(|source| source.read(cx).reads_credentials())
    }

    pub(super) fn select_provider_for_row(&mut self, id: &str) {
        self.providers.tab = match id {
            "providers-tab-github" => ProviderTab::GitHub,
            "providers-tab-gitlab" => ProviderTab::GitLab,
            "providers-tab-azure-devops" => ProviderTab::AzureDevOps,
            #[cfg(feature = "reviews")]
            // `greptile` was the tab before review services.
            "providers-tab-reviews" | "providers-tab-greptile" => ProviderTab::Reviews,
            _ => return,
        };
    }

    pub(super) fn open_providers(&mut self, cx: &mut Context<Self>) {
        self.ensure_github_provider(cx);
        self.open_gitlab_provider(cx);
        self.open_azure_devops_provider(cx);
        #[cfg(feature = "reviews")]
        if self.config.features.review_services {
            self.open_reviews_provider(cx);
        }
    }

    pub(super) fn sync_provider_fields(&self, cx: &mut Context<Self>) {
        let (config, theme) = (&self.config, &self.theme);
        self.providers.github.sync_appearance(config, theme, cx);
        self.providers.gitlab.sync_appearance(config, theme, cx);
        self.providers
            .azure_devops
            .sync_appearance(config, theme, cx);
        #[cfg(feature = "reviews")]
        self.providers.reviews.sync_appearance(config, theme, cx);
    }

    pub(super) fn providers_config_changed(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "reviews")]
        self.reviews_config_changed(cx);
        #[cfg(not(feature = "reviews"))]
        let _ = cx;
    }

    pub(super) fn render_providers(&self, cx: &mut Context<Self>) -> Div {
        let visible = ProviderTab::visible(&self.config);
        let active = if visible.contains(&self.providers.tab) {
            self.providers.tab
        } else {
            ProviderTab::GitHub
        };
        let mut tabs = div().row().flex_wrap().gap(px(8.)).mt(px(16.));
        for tab in visible {
            let key = tab.key();
            let selected = active == tab;
            let label = tab.label();
            let icon_path = tab.icon();
            let color = if selected {
                self.theme.foreground
            } else {
                self.theme.subtext()
            };
            let name = SharedString::from(label.clone());
            let content = div()
                .row()
                .items_center()
                .gap(px(6.))
                .whitespace_nowrap()
                .text_color(rgb(color))
                .child(
                    svg()
                        .flex_none()
                        .path(icon_path)
                        .size(px(14.))
                        .text_color(rgb(color)),
                )
                .child(label);
            let button = self
                .control_choice(format!("providers-tab-{key}"), content, selected, true)
                .debug_selector(move || format!("providers-tab-{key}"))
                .role(Role::Tab)
                .aria_label(name)
                .aria_selected(selected)
                .flex_none()
                .px(px(12.))
                .py(px(6.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.providers.tab = tab;
                    this.open_providers(cx);
                    cx.notify();
                }));
            tabs = tabs.child(button);
        }

        let body = match active {
            ProviderTab::GitHub => self.render_github_provider(cx),
            ProviderTab::GitLab => self.render_gitlab_provider(cx),
            ProviderTab::AzureDevOps => self.render_azure_devops_provider(cx),
            #[cfg(feature = "reviews")]
            ProviderTab::Reviews => self.render_reviews_provider(cx),
        };

        div()
            .debug_selector(|| "settings-providers-page".into())
            .flex()
            .flex_col()
            .child(tabs)
            .child(body)
    }

    /// Count of connected providers for the sidebar badge, if any.
    pub(super) fn providers_badge(&self, cx: &App) -> Option<String> {
        let mut count = 0usize;
        if let Some(source) = self.source.upgrade() {
            let win = source.read(cx);
            if win.menu.github.connected() {
                count += 1;
            }
            #[cfg(feature = "reviews")]
            if win.review_services.is_signed_in() {
                count += 1;
            }
        }
        if !self.providers.gitlab.hosts.is_empty() {
            count += 1;
        }
        if !self.providers.azure_devops.organizations.is_empty() {
            count += 1;
        }
        (count > 0).then(|| fl!("settings-badge-on", count = count))
    }

    /// After a saved token changed: every main window's GitLab and Azure
    /// DevOps views sync again, dropping the token their workers cached, as
    /// the account menu does. Deferred so it runs outside this update.
    pub(super) fn notify_provider_credentials_changed(&self, cx: &mut Context<Self>) {
        cx.defer(crate::SheprdWindow::refresh_all_orchestrators);
        if let Some(source) = self.source.upgrade() {
            source.update(cx, |_win, cx| {
                cx.notify();
            });
        }
    }
}

/// Shared action row helper used across provider cards.
pub(super) fn action_row(buttons: Vec<AnyElement>) -> Div {
    div()
        .row()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .pt(px(2.))
        .children(buttons)
}

/// Builds a Settings-styled button with click handler.
pub(super) fn clickable_button(
    theme: &crate::config::Theme,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let button = ui::button(theme, id, label, enabled);
    if enabled {
        button.on_click(on_click)
    } else {
        button
    }
}
