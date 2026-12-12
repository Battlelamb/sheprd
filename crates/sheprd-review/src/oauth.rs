//! Native OAuth 2.0 + PKCE (S256) flow for Greptile's MCP Protected Resource
//! (`RFC 9728` discovery, `RFC 8414` authorization server metadata, and
//! `RFC 7591` dynamic client registration with a loopback callback listener).

use crate::{
    Error, Result,
    config::validate_api_url,
    mcp::{build_agent, read_bounded},
    store::SavedCredential,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{Duration as ChronoDuration, Utc};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

/// Greptile's authorization server, used when its API omits the metadata.
const GREPTILE_AUTH_SERVER: &str = "https://auth.greptile.com";
const OAUTH_TIMEOUT: Duration = Duration::from_secs(180);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
/// How long to keep listening after the browser returns an error. An
/// authorization server can answer one sign-in twice, as Ory does when its
/// login step runs again (`request_forbidden`) while the first completes, so
/// the code may still follow the error.
const ERROR_GRACE: Duration = Duration::from_secs(15);

/// Scopes the app needs: `read` for reviews and findings, `write` to trigger a
/// review, and `offline_access` for a refresh token. Greptile grants only the
/// scopes asked for, so a sign-in without them cannot call any tool.
const SCOPES: [&str; 3] = ["read", "write", "offline_access"];

/// Discovered OAuth authorization server endpoints and the scopes to ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthMetadata {
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    /// Space-separated scopes to request at registration and authorization.
    pub scope: String,
}

/// Active browser OAuth sign-in waiting for the loopback callback.
pub struct PendingOAuth {
    pub authorize_url: String,
    listener: TcpListener,
    redirect_uri: String,
    state: String,
    verifier: SecretString,
    client_id: String,
    token_endpoint: String,
    custom_server: bool,
    error_grace: Duration,
}

impl std::fmt::Debug for PendingOAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingOAuth")
            .field("redirect_uri", &self.redirect_uri)
            .field("token_endpoint", &self.token_endpoint)
            .finish()
    }
}

/// Discovers OAuth endpoints from `<api_url>/.well-known/oauth-protected-resource`
/// and the authorization server's `/.well-known/oauth-authorization-server`.
pub fn discover(api_url: &str, custom_server: bool) -> Result<OAuthMetadata> {
    let agent = build_agent(custom_server, HTTP_TIMEOUT);
    let base = validate_api_url(api_url)?;
    let prm_url = format!("{base}/.well-known/oauth-protected-resource");
    // Only Greptile's own API is known to use Greptile's sign-in; any other
    // server that names no authorization server does not offer OAuth.
    let greptile = base == crate::config::DEFAULT_API_URL;
    let prm = match fetch_json(&agent, &prm_url) {
        Ok(prm) => prm,
        Err(_) if greptile => Value::default(),
        Err(error) => return Err(error),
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
    let auth_base = validate_api_url(auth_server)?;
    let as_url = format!("{auth_base}/.well-known/oauth-authorization-server");
    let meta = fetch_json(&agent, &as_url)
        .map_err(|e| Error::OAuth(format!("authorization server discovery failed: {e}")))?;
    let authorization_endpoint = meta
        .get("authorization_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::OAuth("missing authorization_endpoint".into()))?;
    let token_endpoint = meta
        .get("token_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::OAuth("missing token_endpoint".into()))?;
    let registration_endpoint = meta
        .get("registration_endpoint")
        .and_then(Value::as_str)
        .map(validate_api_url)
        .transpose()?;
    Ok(OAuthMetadata {
        authorization_endpoint: validate_api_url(authorization_endpoint)?,
        token_endpoint: validate_api_url(token_endpoint)?,
        registration_endpoint,
        scope: requested_scope(&prm),
    })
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

/// Prepares a PKCE loopback OAuth session: binds `127.0.0.1:0`, discovers
/// endpoints, dynamically registers a public client if `configured_client_id` is
/// absent, and builds the browser `authorize_url`.
pub fn start(
    api_url: &str,
    custom_server: bool,
    configured_client_id: Option<&str>,
) -> Result<PendingOAuth> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| Error::OAuth(format!("unable to bind local callback listener: {e}")))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::OAuth(format!("unable to configure callback listener: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| Error::OAuth(format!("unable to read callback port: {e}")))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let metadata = discover(api_url, custom_server)?;

    let client_id = match configured_client_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => id.to_owned(),
        None => register_client(&metadata, &redirect_uri, custom_server)?,
    };

    let verifier_raw = random_token(32)?;
    let challenge = pkce_challenge(&verifier_raw);
    let state = random_token(24)?;
    let resource = format!("{}/mcp", validate_api_url(api_url)?);

    let authorize_url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state={}&resource={}&scope={}",
        metadata.authorization_endpoint,
        encode(&client_id),
        encode(&redirect_uri),
        encode(&challenge),
        encode(&state),
        encode(&resource),
        encode(&metadata.scope),
    );

    Ok(PendingOAuth {
        authorize_url,
        listener,
        redirect_uri,
        state,
        verifier: SecretString::from(verifier_raw),
        client_id,
        token_endpoint: metadata.token_endpoint,
        custom_server,
        error_grace: ERROR_GRACE,
    })
}

impl PendingOAuth {
    /// Shortens the wait after an error redirect, so tests need not sleep.
    #[cfg(test)]
    pub(crate) fn with_error_grace(mut self, grace: Duration) -> Self {
        self.error_grace = grace;
        self
    }

    /// Waits for the browser redirect on the loopback socket (checking
    /// `cancelled` periodically) and exchanges the authorization code for tokens.
    pub fn wait_and_exchange(self, cancelled: impl Fn() -> bool) -> Result<SavedCredential> {
        let mut deadline = Instant::now() + OAUTH_TIMEOUT;
        let mut refused: Option<String> = None;
        let code = loop {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(refused.map_or(Error::OAuthTimeout, Error::OAuth));
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => match handle_callback(&mut stream, &self.state)? {
                    Callback::Code(code) => break code,
                    Callback::Refused(error) => {
                        if refused.is_none() {
                            deadline = deadline.min(Instant::now() + self.error_grace);
                            refused = Some(error);
                        }
                    }
                    Callback::Ignored => {}
                },
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(80));
                }
                Err(err) => {
                    return Err(Error::OAuth(format!("callback accept failed: {err}")));
                }
            }
        };
        exchange_code(
            &self.token_endpoint,
            self.custom_server,
            &self.client_id,
            &code,
            &self.redirect_uri,
            &self.verifier,
        )
    }
}

/// How a sign-in went without a browser, for the conformance checker.
pub(crate) enum Headless {
    /// The authorization endpoint did not redirect straight back: a person
    /// has to approve in a browser.
    NeedsPerson,
    /// It redirected with a code, exchanged for this credential.
    SignedIn(Box<SavedCredential>),
}

impl PendingOAuth {
    /// Follows the authorization URL without a browser, as a server that
    /// approves on its own (a development "fake OAuth" server) allows, and
    /// exchanges the code. With `wrong_verifier`, sends a PKCE verifier that
    /// does not match, which a correct server must refuse.
    pub(crate) fn sign_in_headless(self, wrong_verifier: bool) -> Result<Headless> {
        let agent = build_agent(self.custom_server, HTTP_TIMEOUT);
        let response = agent.get(&self.authorize_url).call()?;
        let status = response.status().as_u16();
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        if !(300..=399).contains(&status) || !location.starts_with(&self.redirect_uri) {
            return Ok(Headless::NeedsPerson);
        }
        let url = url::Url::parse(&location)
            .map_err(|_| Error::OAuth("redirect is not a valid URL".into()))?;
        let param = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        if param("state").as_deref() != Some(self.state.as_str()) {
            return Err(Error::OAuth(
                "redirect did not return the state it was sent".into(),
            ));
        }
        let code = param("code").ok_or_else(|| Error::OAuth("redirect carried no code".into()))?;
        let verifier = if wrong_verifier {
            SecretString::from(random_token(32)?)
        } else {
            self.verifier.clone()
        };
        let credential = exchange_code(
            &self.token_endpoint,
            self.custom_server,
            &self.client_id,
            &code,
            &self.redirect_uri,
            &verifier,
        )?;
        Ok(Headless::SignedIn(Box::new(credential)))
    }
}

/// Refreshes an expired OAuth credential using its `refresh_token`.
pub fn refresh(credential: &SavedCredential, custom_server: bool) -> Result<SavedCredential> {
    let SavedCredential::OAuth {
        refresh_token: Some(refresh_token),
        client_id: Some(client_id),
        token_endpoint: Some(token_endpoint),
        tenant,
        email,
        api_url,
        ..
    } = credential
    else {
        return Err(Error::Authentication);
    };
    let endpoint = validate_api_url(token_endpoint)?;
    let agent = build_agent(custom_server, HTTP_TIMEOUT);
    let form = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={}",
        encode(refresh_token.expose_secret()),
        encode(client_id),
    );
    let response = agent
        .post(&endpoint)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .send(form.as_bytes())?;
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(Error::Authentication);
    }
    let bytes = read_bounded(response)?;
    let reply: TokenReply = serde_json::from_slice(&bytes)?;
    let expires_at = reply
        .expires_in
        .map(|secs| Utc::now() + ChronoDuration::seconds(secs.min(86_400 * 365) as i64));
    Ok(SavedCredential::OAuth {
        access_token: SecretString::from(reply.access_token),
        refresh_token: reply
            .refresh_token
            .map(SecretString::from)
            .or_else(|| Some(refresh_token.clone())),
        expires_at,
        client_id: Some(client_id.clone()),
        token_endpoint: Some(endpoint),
        tenant: tenant.clone(),
        email: email.clone(),
        api_url: api_url.clone(),
    })
}

fn register_client(
    metadata: &OAuthMetadata,
    redirect_uri: &str,
    custom_server: bool,
) -> Result<String> {
    let Some(reg_url) = &metadata.registration_endpoint else {
        return Err(Error::OAuth(
            "authorization server does not advertise dynamic registration; configure oauth_client_id or paste an API key".into(),
        ));
    };
    let agent = build_agent(custom_server, HTTP_TIMEOUT);
    let payload = json!({
        "client_name": "Sheprd",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "scope": metadata.scope,
    });
    let body = serde_json::to_vec(&payload)?;
    let response = agent
        .post(reg_url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .send(&body[..])?;
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(Error::OAuth(format!(
            "dynamic client registration returned HTTP {status}"
        )));
    }
    let bytes = read_bounded(response)?;
    let value: Value = serde_json::from_slice(&bytes)?;
    value
        .get("client_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::OAuth("registration response missing client_id".into()))
}

fn exchange_code(
    token_endpoint: &str,
    custom_server: bool,
    client_id: &str,
    code: &str,
    redirect_uri: &str,
    verifier: &SecretString,
) -> Result<SavedCredential> {
    let agent = build_agent(custom_server, HTTP_TIMEOUT);
    let form = format!(
        "grant_type=authorization_code&client_id={}&code={}&redirect_uri={}&code_verifier={}",
        encode(client_id),
        encode(code),
        encode(redirect_uri),
        encode(verifier.expose_secret()),
    );
    let response = agent
        .post(token_endpoint)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .send(form.as_bytes())?;
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(Error::TokenRejected(status));
    }
    let bytes = read_bounded(response)?;
    let reply: TokenReply = serde_json::from_slice(&bytes)?;
    let expires_at = reply
        .expires_in
        .map(|secs| Utc::now() + ChronoDuration::seconds(secs.min(86_400 * 365) as i64));
    Ok(SavedCredential::OAuth {
        access_token: SecretString::from(reply.access_token),
        refresh_token: reply.refresh_token.map(SecretString::from),
        expires_at,
        client_id: Some(client_id.to_owned()),
        token_endpoint: Some(token_endpoint.to_owned()),
        tenant: None,
        email: None,
        api_url: None,
    })
}

/// What one request to the loopback listener carried.
#[derive(Debug, PartialEq, Eq)]
enum Callback {
    /// An authorization code for this sign-in.
    Code(String),
    /// An error from the authorization server, which a code may still follow.
    Refused(String),
    /// A request for another path, such as `/favicon.ico`.
    Ignored,
}

fn handle_callback(stream: &mut TcpStream, expected_state: &str) -> Result<Callback> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).unwrap_or(0);
    let req = std::str::from_utf8(&buf[..n]).unwrap_or("");
    let path = req
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    if !path.starts_with("/callback") {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return Ok(Callback::Ignored);
    }
    let parsed = url::Url::parse(&format!("http://127.0.0.1{path}"))
        .map_err(|_| Error::OAuth("malformed callback request".into()))?;
    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut description = None;
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => description = Some(v.into_owned()),
            _ => {}
        }
    }
    if let Some(error) = error {
        respond_html(
            stream,
            "Sign-in did not finish. If another tab signed you in, Sheprd will use it; otherwise retry from Sheprd.",
        );
        let error = match description.filter(|d| !d.trim().is_empty()) {
            Some(description) => format!("{error}: {}", description.trim()),
            None => error,
        };
        return Ok(Callback::Refused(error));
    }
    if state.as_deref() != Some(expected_state) {
        respond_html(
            stream,
            "Invalid OAuth state. Please retry sign-in from Sheprd.",
        );
        return Err(Error::OAuth("state mismatch".into()));
    }
    let Some(code) = code.filter(|s| !s.is_empty()) else {
        respond_html(
            stream,
            "Missing authorization code. Please retry from Sheprd.",
        );
        return Err(Error::OAuth("missing authorization code".into()));
    };
    respond_html(
        stream,
        "Signed in. You can close this tab and return to Sheprd.",
    );
    Ok(Callback::Code(code))
}

fn respond_html(stream: &mut TcpStream, message: &str) {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Sheprd · Review service</title>\
         <body style=\"font-family:system-ui,sans-serif;padding:40px;text-align:center\">\
         <h2>{message}</h2></body>"
    );
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes());
}

fn fetch_json(agent: &ureq::Agent, url: &str) -> Result<Value> {
    let response = agent
        .get(url)
        .header("Accept", "application/json")
        .header(
            "User-Agent",
            &format!("sheprd/{}", sheprd_updater::APP_VERSION),
        )
        .call()?;
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(Error::Status(status));
    }
    let bytes = read_bounded(response)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Computes an RFC 7636 S256 PKCE code challenge from `verifier`.
pub(crate) fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn random_token(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| Error::OAuth(format!("randomness unavailable: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

fn encode(raw: &str) -> String {
    utf8_percent_encode(raw, NON_ALPHANUMERIC).to_string()
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}
