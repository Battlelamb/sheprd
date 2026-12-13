//! `[reviews]` configuration: the review services Sheprd reads findings from
//! (Greptile, a self-hosted reviewer, or any server that speaks the review
//! protocol), each with its API URL, optional organization tenant, and
//! security findings toggle. Tokens never live in the config file.
//!
//! The legacy `[greptile]` table still loads, as the single Greptile service.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};

/// Default Greptile API origin.
pub const DEFAULT_API_URL: &str = "https://api.greptile.com";

/// Default web dashboard URL for creating Greptile API keys.
pub const API_KEYS_URL: &str = "https://app.greptile.com/api";

/// Id of the Greptile service, whose credential keeps its pre-services
/// keyring entry and `GREPTILE_API_KEY` override.
pub const GREPTILE_ID: &str = "greptile";

/// Most review services one config may list.
pub const MAX_SERVICES: usize = 8;

/// Which preset a service started from. Every kind speaks the same protocol;
/// the kind only picks defaults (Greptile's URL) and the Settings wording.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    /// Greptile's hosted service (default URL `https://api.greptile.com`).
    #[default]
    Greptile,
    /// Sheprd's own reviewer container, run by the user.
    SelfHosted,
    /// Any other server that passes `sheprd review-service check`.
    Custom,
}

impl ServiceKind {
    /// The key written to `kind = "..."`.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Greptile => "greptile",
            Self::SelfHosted => "self_hosted",
            Self::Custom => "custom",
        }
    }
}

/// One `[[reviews.services]]` entry.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ServiceConfig {
    /// Stable id: names the credential and the source tag on findings.
    pub id: String,
    /// Display name; empty shows the kind's default name.
    pub name: String,
    pub kind: ServiceKind,
    /// Whether Sheprd reads findings from this service.
    pub enabled: bool,
    /// API base URL; required unless `kind` is `greptile`.
    pub api_url: Option<String>,
    /// Optional pre-registered OAuth client ID; when unset, dynamic client
    /// registration is used against the service's authorization server.
    pub oauth_client_id: Option<String>,
    /// Fetch and display security findings alongside code review issues.
    pub security_findings: bool,
    /// Organization handle or ID sent via `X-Greptile-Tenant` for multi-org OAuth.
    pub tenant: Option<String>,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            id: GREPTILE_ID.to_owned(),
            name: String::new(),
            kind: ServiceKind::Greptile,
            enabled: true,
            api_url: None,
            oauth_client_id: None,
            security_findings: true,
            tenant: None,
        }
    }
}

impl ServiceConfig {
    /// A new entry of `kind` with id `id`.
    pub fn new(id: impl Into<String>, kind: ServiceKind) -> Self {
        Self {
            id: id.into(),
            kind,
            ..Self::default()
        }
    }

    /// The name shown in Settings and on finding tags.
    pub fn display_name(&self) -> &str {
        let name = self.name.trim();
        if !name.is_empty() {
            return name;
        }
        match self.kind {
            ServiceKind::Greptile => "Greptile",
            ServiceKind::SelfHosted => "Sheprd Reviewer",
            ServiceKind::Custom => self.id.as_str(),
        }
    }

    /// Up to three characters tagging this service's findings in the rail.
    pub fn short_tag(&self) -> String {
        self.display_name()
            .split(|c: char| !c.is_alphanumeric())
            .filter_map(|word| word.chars().next())
            .take(2)
            .flat_map(char::to_uppercase)
            .collect()
    }

    /// Normalized API base URL without a trailing slash, validated as HTTP(S).
    /// Non-loopback endpoints must use HTTPS. Only Greptile has a default.
    pub fn resolved_api_url(&self) -> Result<String> {
        match self
            .api_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => validate_api_url(raw),
            None if self.kind == ServiceKind::Greptile => validate_api_url(DEFAULT_API_URL),
            None => Err(Error::MissingApiUrl(self.id.clone())),
        }
    }

    /// Trimmed non-empty tenant handle or ID, when configured.
    pub fn resolved_tenant(&self) -> Option<&str> {
        self.tenant
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Whether the API URL is anything other than Greptile's hosted one, so
    /// platform certificates (corporate CAs) are trusted.
    pub fn is_custom_server(&self) -> bool {
        match self
            .api_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(url) => url.trim_end_matches('/') != DEFAULT_API_URL,
            None => self.kind != ServiceKind::Greptile,
        }
    }

    /// Whether this is the Greptile service that owns the legacy credential.
    pub fn is_greptile_id(&self) -> bool {
        self.id == GREPTILE_ID
    }
}

/// The `[reviews]` table.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewsConfig {
    /// Allow saving credentials in a private `0600` file on platforms where a
    /// keyring is otherwise required.
    pub allow_plaintext_credentials: bool,
    pub services: Vec<ServiceConfig>,
}

impl Default for ReviewsConfig {
    /// Greptile alone, as before services existed.
    fn default() -> Self {
        Self {
            allow_plaintext_credentials: false,
            services: vec![ServiceConfig::default()],
        }
    }
}

impl ReviewsConfig {
    /// Checks ids and URLs: at most [`MAX_SERVICES`], each id valid and used
    /// once, and every enabled service's URL valid.
    pub fn check(&self) -> Result<()> {
        if self.services.len() > MAX_SERVICES {
            return Err(Error::TooManyServices(MAX_SERVICES));
        }
        for (index, service) in self.services.iter().enumerate() {
            validate_service_id(&service.id)?;
            if self.services[..index].iter().any(|s| s.id == service.id) {
                return Err(Error::DuplicateServiceId(service.id.clone()));
            }
            if service.enabled || service.api_url.is_some() {
                service.resolved_api_url()?;
            }
        }
        Ok(())
    }

    /// The service with `id`.
    pub fn service(&self, id: &str) -> Option<&ServiceConfig> {
        self.services.iter().find(|s| s.id == id)
    }

    /// Enabled services, in the order Settings lists them.
    pub fn enabled(&self) -> impl Iterator<Item = &ServiceConfig> {
        self.services.iter().filter(|s| s.enabled)
    }

    /// An id for a new service of `kind` that no entry uses yet.
    pub fn free_id(&self, kind: ServiceKind) -> String {
        let base = match kind {
            ServiceKind::Greptile => GREPTILE_ID,
            ServiceKind::SelfHosted => "self-hosted",
            ServiceKind::Custom => "custom",
        };
        (1..)
            .map(|n| {
                if n == 1 {
                    base.to_owned()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|id| self.service(id).is_none())
            .unwrap_or_else(|| base.to_owned())
    }
}

/// The legacy `[greptile]` table, read when `[reviews]` is absent.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct LegacyGreptileConfig {
    pub allow_plaintext_credentials: bool,
    pub api_url: Option<String>,
    pub oauth_client_id: Option<String>,
    pub security_findings: Option<bool>,
    pub tenant: Option<String>,
}

impl LegacyGreptileConfig {
    /// The same settings as a one-service `[reviews]` table.
    pub fn into_reviews(self) -> ReviewsConfig {
        ReviewsConfig {
            allow_plaintext_credentials: self.allow_plaintext_credentials,
            services: vec![ServiceConfig {
                api_url: self.api_url,
                oauth_client_id: self.oauth_client_id,
                security_findings: self.security_findings.unwrap_or(true),
                tenant: self.tenant,
                ..ServiceConfig::default()
            }],
        }
    }
}

/// Checks a service id: 1-32 of `a-z`, `0-9`, `-`, not starting with `-`.
pub fn validate_service_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 32
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidServiceId(id.to_owned()))
    }
}

/// Validates and normalizes a review service API base URL. Allows `https://`
/// for any host and `http://` only for loopback addresses (local servers and
/// tests).
pub fn validate_api_url(raw: &str) -> Result<String> {
    sheprd_mcp::client::validate_api_url(raw).map_err(Into::into)
}
