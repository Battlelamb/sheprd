use chrono::{DateTime, Utc};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
/// Where the active credential came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `GREPTILE_API_KEY` environment variable (read-only from the app;
    /// Greptile only).
    Environment,
    /// Saved organization API key.
    ApiKey,
    /// Saved browser OAuth 2.0 session.
    OAuth,
}

/// Persisted credential payload (serialized as JSON inside `sheprd-credentials`).
#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedCredential {
    ApiKey {
        #[serde(serialize_with = "serialize_secret")]
        token: SecretString,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        organization: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// The API URL this credential was issued for; a service whose URL
        /// differs refuses it. Absent on credentials saved before binding.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_url: Option<String>,
    },
    OAuth {
        #[serde(serialize_with = "serialize_secret")]
        access_token: SecretString,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            serialize_with = "serialize_opt_secret"
        )]
        refresh_token: Option<SecretString>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_endpoint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tenant: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        email: Option<String>,
        /// The API URL this credential was issued for; a service whose URL
        /// differs refuses it. Absent on credentials saved before binding.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_url: Option<String>,
    },
}

fn serialize_secret<S>(secret: &SecretString, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(secret.expose_secret())
}

fn serialize_opt_secret<S>(secret: &Option<SecretString>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    match secret {
        Some(secret) => serializer.serialize_some(secret.expose_secret()),
        None => serializer.serialize_none(),
    }
}

impl std::fmt::Debug for SavedCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ApiKey {
                organization,
                label,
                ..
            } => f
                .debug_struct("ApiKey")
                .field("organization", organization)
                .field("label", label)
                .field("token", &"[redacted]")
                .finish(),
            Self::OAuth {
                expires_at,
                tenant,
                email,
                ..
            } => f
                .debug_struct("OAuth")
                .field("expires_at", expires_at)
                .field("tenant", tenant)
                .field("email", email)
                .field("access_token", &"[redacted]")
                .finish(),
        }
    }
}

impl SavedCredential {
    /// Bearer token for `Authorization: Bearer ...`.
    pub fn bearer(&self) -> &SecretString {
        match self {
            Self::ApiKey { token, .. } => token,
            Self::OAuth { access_token, .. } => access_token,
        }
    }

    /// The API URL this credential is bound to, when bound.
    pub fn api_url(&self) -> Option<&str> {
        match self {
            Self::ApiKey { api_url, .. } | Self::OAuth { api_url, .. } => api_url.as_deref(),
        }
    }

    /// Binds this credential to `url` (normalized), so it is never sent to
    /// a server at another address.
    pub fn bind(&mut self, url: String) {
        match self {
            Self::ApiKey { api_url, .. } | Self::OAuth { api_url, .. } => *api_url = Some(url),
        }
    }

    /// Source kind of this saved credential.
    pub fn source(&self) -> Source {
        match self {
            Self::ApiKey { .. } => Source::ApiKey,
            Self::OAuth { .. } => Source::OAuth,
        }
    }

    /// Optional tenant handle/ID (applies to OAuth credentials; API keys are
    /// already bound to a single organization).
    pub fn tenant(&self) -> Option<&str> {
        match self {
            Self::ApiKey { .. } => None,
            Self::OAuth { tenant, .. } => tenant.as_deref().filter(|s| !s.is_empty()),
        }
    }

    /// Human-readable account identity for Settings display.
    pub fn display_identity(&self) -> Option<&str> {
        match self {
            Self::ApiKey {
                label,
                organization,
                ..
            } => label
                .as_deref()
                .or(organization.as_deref())
                .filter(|s| !s.is_empty()),
            Self::OAuth { email, tenant, .. } => email
                .as_deref()
                .or(tenant.as_deref())
                .filter(|s| !s.is_empty()),
        }
    }

    /// Whether an OAuth access token is expired or within 60 seconds of expiry.
    pub fn needs_refresh(&self, now: DateTime<Utc>) -> bool {
        match self {
            Self::ApiKey { .. } => false,
            Self::OAuth { expires_at, .. } => {
                expires_at.is_some_and(|exp| exp <= now + chrono::Duration::seconds(60))
            }
        }
    }
}
