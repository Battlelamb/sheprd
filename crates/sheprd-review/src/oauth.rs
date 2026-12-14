//! Review providers supply their discovery defaults and scope policy.
use crate::{Error, Result, config::validate_api_url, store::SavedCredential};
use serde_json::Value;
#[cfg(test)]
pub(crate) use sheprd_mcp::client::oauth::pkce_challenge;
use sheprd_mcp::client::oauth::{self, agent, fetch_json};
pub use sheprd_mcp::client::oauth::{Headless, OAuthMetadata};
/// Greptile's authorization server, used when its API omits the metadata.
const GREPTILE_AUTH_SERVER: &str = "https://auth.greptile.com";
/// Scopes the app needs: `read` for reviews and findings, `write` to trigger a
/// review, and `offline_access` for a refresh token. Greptile grants only the
/// scopes asked for, so a sign-in without them cannot call any tool.
const SCOPES: [&str; 3] = ["read", "write", "offline_access"];

/// Discovers OAuth endpoints from `<api_url>/.well-known/oauth-protected-resource`
/// and the authorization server's `/.well-known/oauth-authorization-server`.
pub fn discover(api_url: &str, custom_server: bool) -> Result<OAuthMetadata> {
    let base = validate_api_url(api_url)?;
    let agent = agent(Some(&base), custom_server)?;
    let prm_url = format!("{base}/.well-known/oauth-protected-resource");
    // Only Greptile's own API is known to use Greptile's sign-in; any other
    // server that names no authorization server does not offer OAuth.
    let greptile = base == crate::config::DEFAULT_API_URL;
    let prm = match fetch_json(&agent, &prm_url) {
        Ok(prm) => prm,
        Err(_) if greptile => Value::default(),
        Err(error) => return Err(error.into()),
    };
    let named = prm
        .get("authorization_servers")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str);
    let auth_server = match named {
        Some(server) => server,
        None if greptile => GREPTILE_AUTH_SERVER,
        None => {
            return Err(Error::OAuth(
                "protected resource metadata names no authorization server".into(),
            ));
        }
    };
    if named.is_some()
        && !prm["resource"]
            .as_str()
            .is_some_and(|id| id == base || id == format!("{base}/mcp"))
    {
        return Err(Error::OAuth(
            "protected resource identifier mismatch".into(),
        ));
    }
    Ok(oauth::metadata(
        &base,
        auth_server,
        requested_scope(&prm),
        custom_server,
    )?)
}
/// [`SCOPES`] narrowed to those the protected resource advertises, since a
/// server may refuse a sign-in asking for one it does not know. The resource's
/// list decides rather than the authorization server's, which omits `write`
/// on api.greptile.com although it accepts it.
fn requested_scope(prm: &Value) -> String {
    let advertised = prm.get("scopes_supported").and_then(Value::as_array);
    let supported: Vec<&str> = SCOPES
        .into_iter()
        .filter(|scope| {
            advertised.is_some_and(|list| list.iter().any(|s| s.as_str() == Some(*scope)))
        })
        .collect();
    if supported.is_empty() {
        SCOPES.join(" ")
    } else {
        supported.join(" ")
    }
}

pub struct PendingOAuth(oauth::PendingOAuth);
impl std::ops::Deref for PendingOAuth {
    type Target = oauth::PendingOAuth;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl PendingOAuth {
    #[cfg(test)]
    pub(crate) fn with_error_grace(self, grace: std::time::Duration) -> Self {
        Self(self.0.with_error_grace(grace))
    }
    pub fn wait_and_exchange(self, cancelled: impl Fn() -> bool) -> Result<SavedCredential> {
        Ok(self.0.wait_and_exchange(cancelled)?)
    }
    pub(crate) fn sign_in_headless(self, wrong: bool) -> Result<Headless> {
        Ok(self.0.sign_in_headless(wrong)?)
    }
}
/// Prepares a PKCE loopback OAuth session: binds `127.0.0.1:0`, discovers
/// endpoints, dynamically registers a public client if `configured_client_id` is
/// absent, and builds the browser `authorize_url`.
pub fn start(
    api_url: &str,
    custom_server: bool,
    configured_client_id: Option<&str>,
) -> Result<PendingOAuth> {
    let resource = format!("{}/mcp", validate_api_url(api_url)?);
    Ok(PendingOAuth(oauth::start(
        discover(api_url, custom_server)?,
        &resource,
        custom_server,
        configured_client_id,
    )?))
}
pub fn refresh(credential: &SavedCredential, custom_server: bool) -> Result<SavedCredential> {
    Ok(oauth::refresh(credential, custom_server, None)?)
}
