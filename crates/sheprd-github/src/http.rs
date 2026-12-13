//! Bounded HTTP against GitHub: a size-capped reader, redacted authorization
//! headers, the GraphQL call, and the account-wide rate-limit cooldown. Remote
//! diagnostics stay bounded so a hostile response cannot flood the UI.

use super::{Result, Server, ServerToken, log};
use crate::Error;
use chrono::{DateTime, Utc};
use secrecy::{ExposeSecret, ExposeSecretMut, SecretBox as Secret, SecretString};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sheprd_updater::{quota_exhausted, rate_limit_reset};
use std::{
    io::Read,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) const LIMIT: u64 = 2 * 1024 * 1024;

/// An agent for requests to `server`. An Enterprise Server is verified
/// against the system's certificates, because an organization often issues
/// its certificate from its own authority.
pub(super) fn agent(server: &Server, timeout: Duration) -> ureq::Agent {
    let roots = match server {
        Server::GitHub => ureq::tls::RootCerts::WebPki,
        Server::Enterprise(_) => ureq::tls::RootCerts::PlatformVerifier,
    };
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build())
        .build()
        .into()
}

pub(super) fn response<T: DeserializeOwned>(
    context: &'static str,
    response: ureq::http::Response<ureq::Body>,
) -> Result<T> {
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        log::http(context, status, response.headers());
        let headers = response.headers();
        return Err(match status {
            401 => Error::Authentication,
            403 if !quota_exhausted(headers) => Error::Forbidden,
            403 | 429 => Error::RateLimit {
                reset: rate_limit_reset(headers, Utc::now()),
            },
            status => Error::Status(status),
        });
    }
    body(context, status, response)
}

/// A response's bounded JSON body, whatever its status.
fn body<T: DeserializeOwned>(
    context: &'static str,
    status: u16,
    mut response: ureq::http::Response<ureq::Body>,
) -> Result<T> {
    // Allocate the bounded capacity up front: no reallocations leave old body
    // fragments behind, and partial reads are wiped even on I/O errors.
    let mut bytes = Zeroizing::new(Vec::with_capacity(LIMIT as usize + 1));
    response
        .body_mut()
        .as_reader()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(Error::Read)?;
    if bytes.len() > LIMIT as usize {
        tracing::warn!(
            category = "github_http",
            context,
            status,
            "GitHub response exceeded the size limit"
        );
        return Err(Error::Size);
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        // The body may hold credentials, so only its shape is recorded.
        tracing::warn!(
            category = "github_http",
            context,
            status,
            bytes = bytes.len() as u64,
            "GitHub response was not the expected JSON"
        );
        Error::json(error)
    })
}

pub fn graphql(
    context: &'static str,
    token: &ServerToken,
    query: &str,
    variables: Value,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
    cooldown: &mut Option<Duration>,
) -> Result<Value> {
    let deadline = Instant::now() + timeout;
    if cancelled() {
        return Err(crate::pull_request::Error::Cancelled.into());
    }
    let repository = requested_repository(&variables);
    let (result, exchange) = post(context, token, query, variables, deadline, cooldown)?;
    if cancelled() {
        return Err(crate::pull_request::Error::Cancelled.into());
    }
    if let Some(errors) = result.get("errors") {
        let kind = log::token_kind(&token.token);
        log::graphql(context, kind, &exchange, errors);
        if errors.as_array().is_some_and(|errors| {
            errors.iter().any(|error| {
                matches!(
                    error["type"].as_str(),
                    Some("RATE_LIMIT" | "RATE_LIMITED" | "FORBIDDEN" | "UNAUTHORIZED")
                )
            })
        }) {
            *cooldown = Some(pause_until(exchange.reset, Utc::now()));
        }
        return Err(query_error(errors, repository, kind, exchange.reset));
    }
    Ok(result)
}

/// A query of aliased fields, each answered as its own `repository`: an error
/// whose path starts at one alias fails only that one, as GitHub reports a
/// repository it would not show beside ones it did. An exhausted quota, or an
/// error no alias claims, fails the whole request. Pull request lookups are
/// its only caller, so failures are logged under their context.
pub fn graphql_aliases(
    token: &ServerToken,
    query: &str,
    variables: Value,
    aliases: &[(String, String)],
    timeout: Duration,
    cancelled: impl Fn() -> bool,
    cooldown: &mut Option<Duration>,
) -> Result<Vec<Result<Value>>> {
    let deadline = Instant::now() + timeout;
    if cancelled() {
        return Err(crate::pull_request::Error::Cancelled.into());
    }
    let (result, exchange) = post("pull_request", token, query, variables, deadline, cooldown)?;
    if cancelled() {
        return Err(crate::pull_request::Error::Cancelled.into());
    }
    let kind = log::token_kind(&token.token);
    if let Some(errors) = result.get("errors") {
        log::graphql("pull_request", kind, &exchange, errors);
    }
    split_aliases(result, aliases, kind, exchange.reset, Utc::now(), cooldown)
}

/// Each alias's answer, or the error that fails the whole request. Pure, so
/// the attribution of errors to aliases is testable without GitHub.
pub(super) fn split_aliases(
    mut result: Value,
    aliases: &[(String, String)],
    token_kind: &str,
    reset: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    cooldown: &mut Option<Duration>,
) -> Result<Vec<Result<Value>>> {
    let errors = result
        .get_mut("errors")
        .map(Value::take)
        .unwrap_or_default();
    let listed = errors.as_array().map(Vec::as_slice).unwrap_or_default();
    let typed = |types: &[&str]| {
        listed.iter().any(|error| {
            error["type"]
                .as_str()
                .is_some_and(|kind| types.contains(&kind))
        })
    };
    if typed(&["RATE_LIMIT", "RATE_LIMITED", "FORBIDDEN", "UNAUTHORIZED"]) {
        *cooldown = Some(pause_until(reset, now));
    }
    let claimed = |error: &Value| {
        error["path"][0]
            .as_str()
            .is_some_and(|alias| aliases.iter().any(|(known, _)| known == alias))
    };
    if typed(&["RATE_LIMIT", "RATE_LIMITED"]) || !listed.iter().all(claimed) {
        return Err(query_error(&errors, None, token_kind, reset));
    }
    Ok(aliases
        .iter()
        .map(|(alias, repository)| {
            let own: Vec<Value> = listed
                .iter()
                .filter(|error| error["path"][0].as_str() == Some(alias))
                .map(|error| {
                    // Re-rooted so the alias reads as the single query's field.
                    let mut error = error.clone();
                    error["path"][0] = Value::from("repository");
                    error
                })
                .collect();
            if own.is_empty() {
                let answer = result["data"][alias.as_str()].take();
                Ok(serde_json::json!({"data": {"repository": answer}}))
            } else {
                Err(query_error(
                    &Value::Array(own),
                    Some(repository.clone()),
                    token_kind,
                    reset,
                ))
            }
        })
        .collect())
}

/// A GraphQL mutation the user asked for. It is sent once and never retried
/// or cancelled midway; a refusal carries GitHub's own reason (cleaned and
/// bounded) because "the branch moved" or "not mergeable" is the answer the
/// user needs, and a generic failure would invite a blind retry.
pub fn mutation(
    context: &'static str,
    token: &ServerToken,
    query: &str,
    variables: Value,
    timeout: Duration,
) -> Result<Value> {
    // No account-wide cooldown: nothing retries a mutation to honour one.
    let repository = requested_repository(&variables);
    let (result, exchange) = post(
        context,
        token,
        query,
        variables,
        Instant::now() + timeout,
        &mut None,
    )?;
    if let Some(errors) = result.get("errors") {
        let kind = log::token_kind(&token.token);
        log::graphql(context, kind, &exchange, errors);
        return Err(query_error(errors, repository, kind, exchange.reset));
    }
    Ok(result)
}

/// A REST read of `path` under the token's server's REST API, such as
/// `/repos/OWNER/REPO/security-advisories`, through the same bounded reader
/// and typed refusals as GraphQL. Callers build `path` from names they have
/// validated; nothing here escapes it. The answer is read straight into
/// `T`, so fields `T` leaves out are skipped rather than held.
pub fn rest<T: DeserializeOwned>(
    context: &'static str,
    token: &ServerToken,
    path: &str,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<T> {
    if cancelled() {
        return Err(crate::pull_request::Error::Cancelled.into());
    }
    if let Some(transport) = crate::transport::transport() {
        let reply = transport.send(crate::transport::TransportRequest {
            method: crate::transport::TransportMethod::Get,
            server: &token.server,
            path,
            body: None,
        })?;
        return crate::transport::parse_response(context, &reply);
    }
    let agent = agent(&token.server, timeout);
    let read = |url: &str| {
        agent
            .get(url)
            .header("User-Agent", "Sheprd")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("Authorization", authorization(&token.token)?)
            .call()
            .map_err(log::network(context))
    };
    let mut reply = read(&format!("{}{path}", token.server.rest_root()))?;
    let moved = moved_to(
        &token.server,
        reply.status().as_u16(),
        reply
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok()),
    )
    .map(str::to_owned);
    if let Some(url) = moved {
        if cancelled() {
            return Err(crate::pull_request::Error::Cancelled.into());
        }
        reply = read(&url)?;
    }
    if cancelled() {
        return Err(crate::pull_request::Error::Cancelled.into());
    }
    response(context, reply)
}

/// A REST write the user asked for, such as a merge: `body` sent with `PUT`
/// to `path` under the token's server's REST API. Like [`mutation`] it is sent
/// once, never retried, and never redirected, and a refusal GitHub explains
/// (400, 409, 422) carries its message, cleaned and bounded, because "not
/// ready to merge" is the answer the user needs. Callers build `path` from
/// names they have validated.
pub fn rest_put(
    context: &'static str,
    token: &ServerToken,
    path: &str,
    body: &Value,
    timeout: Duration,
) -> Result<Value> {
    if let Some(transport) = crate::transport::transport() {
        let reply = transport.send(crate::transport::TransportRequest {
            method: crate::transport::TransportMethod::Put,
            server: &token.server,
            path,
            body: Some(body),
        })?;
        let status = reply.status;
        if matches!(status, 400 | 409 | 422) {
            let answer: Value = serde_json::from_slice(&reply.body).map_err(Error::json)?;
            return Err(refusal(&answer).map_or(Error::Status(status), Error::Rejected));
        }
        return crate::transport::parse_response(context, &reply);
    }
    let reply = agent(&token.server, timeout)
        .put(format!("{}{path}", token.server.rest_root()))
        .header("User-Agent", "Sheprd")
        .header("Accept", "application/vnd.github+json")
        .header("Content-Type", "application/json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("Authorization", authorization(&token.token)?)
        .send(body.to_string().as_bytes())
        .map_err(log::network(context))?;
    let status = reply.status().as_u16();
    if matches!(status, 400 | 409 | 422) {
        log::http(context, status, reply.headers());
        let answer: Value = self::body(context, status, reply)?;
        return Err(refusal(&answer).map_or(Error::Status(status), Error::Rejected));
    }
    response(context, reply)
}

/// The message a REST refusal gives, as display text.
pub(super) fn refusal(answer: &Value) -> Option<String> {
    rejection(&serde_json::json!([{"message": answer.get("message")?}]))
}

/// Where GitHub says a moved repository's read continues. A transferred or
/// renamed repository answers REST under its old name with a redirect, which
/// is followed once and only within the server's API: the request carries
/// the token, so nothing else may be named by a response.
pub(super) fn moved_to<'a>(
    server: &Server,
    status: u16,
    location: Option<&'a str>,
) -> Option<&'a str> {
    location.filter(|url| {
        matches!(status, 301 | 302 | 307 | 308)
            && url
                .strip_prefix(server.rest_root().as_str())
                .is_some_and(|path| path.starts_with('/'))
    })
}

/// The `owner/repo` a request names, so a refusal can say which repository
/// GitHub would not show. Every repository query here uses these variables.
fn requested_repository(variables: &Value) -> Option<String> {
    let owner = variables.get("owner")?.as_str()?;
    let repo = variables.get("repo")?.as_str()?;
    Some(format!("{owner}/{repo}"))
}

/// What to do when GitHub reports an existing repository as missing. A GitHub
/// App user token only reaches repositories the App is installed on, and no
/// token reaches another account's private repositories, such as those of an
/// Enterprise Managed User, which an additional account can read instead.
pub fn hidden_hint(app_token: bool) -> &'static str {
    if app_token {
        "This GitHub App sign-in only reaches repositories the App is installed on: install it for the repository's owner and approve the permissions it asks for, or add the account that owns it on the GitHub page."
    } else {
        "Check the remote, the token's repository access, and SSO authorization, or add the account that owns it on the GitHub page."
    }
}

/// Why GitHub answered a GraphQL request with errors, so the user reads the
/// cause and when to retry instead of a generic failure. An exhausted quota
/// wins; then a repository the credential cannot see; then GitHub's own
/// words.
pub(super) fn query_error(
    errors: &Value,
    repository: Option<String>,
    token_kind: &str,
    reset: Option<DateTime<Utc>>,
) -> Error {
    let listed = errors.as_array().map(Vec::as_slice).unwrap_or_default();
    if listed
        .iter()
        .any(|error| matches!(error["type"].as_str(), Some("RATE_LIMIT" | "RATE_LIMITED")))
    {
        return Error::RateLimit { reset };
    }
    // Only a refusal of the mutation itself is a merge permission failure.
    // A nested field can fail even after GitHub has accepted the write.
    if token_kind == "github_app_user"
        && let [error] = listed
        && error["type"] == "FORBIDDEN"
        && error["path"] == serde_json::json!(["mergePullRequest"])
    {
        return crate::pr_actions::Error::AppMergeDenied.into();
    }
    let hidden = listed.iter().any(|error| {
        error["type"].as_str() == Some("NOT_FOUND")
            && error["path"] == serde_json::json!(["repository"])
    });
    if let Some(repository) = repository.filter(|_| hidden) {
        return Error::RepositoryHidden {
            repository,
            app_token: token_kind == "github_app_user",
        };
    }
    rejection(errors).map_or(Error::Query, Error::Rejected)
}

/// GraphQL endpoints that tests stand in for GitHub, by the token that reads
/// them, so a test's fake never answers another test's calls.
#[cfg(any(test, feature = "test-support"))]
static FAKE_GRAPHQL: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// Sends GraphQL calls made with `token` to `url` instead of GitHub, for
/// the rest of the test process.
#[cfg(any(test, feature = "test-support"))]
pub fn fake_graphql(token: &str, url: String) {
    if let Ok(mut fakes) = FAKE_GRAPHQL.lock() {
        fakes.retain(|(fake, _)| fake != token);
        fakes.push((token.to_owned(), url));
    }
}

fn graphql_url(token: &ServerToken) -> String {
    #[cfg(any(test, feature = "test-support"))]
    if let Some((_, url)) = FAKE_GRAPHQL.lock().ok().and_then(|fakes| {
        fakes
            .iter()
            .find(|(fake, _)| fake == token.token.expose_secret())
            .cloned()
    }) {
        return url;
    }
    token.server.graphql_url()
}

/// One GraphQL POST, its bounded JSON body, and the headers that explain a
/// failure GraphQL reports with a 200. `context` names the caller in the log,
/// so each feature's share of the account's quota can be read from it.
fn post(
    context: &'static str,
    token: &ServerToken,
    query: &str,
    variables: Value,
    deadline: Instant,
    cooldown: &mut Option<Duration>,
) -> Result<(Value, log::Exchange)> {
    let payload = serde_json::json!({"query":query,"variables":variables});
    if let Some(transport) = crate::transport::transport() {
        let started = Instant::now();
        let reply = transport.send(crate::transport::TransportRequest {
            method: crate::transport::TransportMethod::Post,
            server: &token.server,
            path: "/graphql",
            body: Some(&payload),
        })?;
        let headers = reply.header_map();
        log::usage(context, reply.status, started.elapsed(), &headers);
        *cooldown = pr_cooldown(reply.status, &headers, std::time::SystemTime::now());
        crate::quota::record(&token.token, &headers);
        let exchange = log::Exchange::new(&headers);
        let result: Value = crate::transport::parse_response(context, &reply)?;
        return Ok((result, exchange));
    }
    let body = payload.to_string();
    let timeout = deadline
        .checked_duration_since(Instant::now())
        .ok_or(crate::pull_request::Error::Timeout)?;
    let started = Instant::now();
    let reply = agent(&token.server, timeout)
        .post(graphql_url(token))
        .header("User-Agent", "Sheprd")
        .header("Accept", "application/vnd.github+json")
        .header("Content-Type", "application/json")
        .header("Authorization", authorization(&token.token)?)
        .send(body.as_bytes())
        .map_err(log::network(context))?;
    log::usage(
        context,
        reply.status().as_u16(),
        started.elapsed(),
        reply.headers(),
    );
    *cooldown = pr_cooldown(
        reply.status().as_u16(),
        reply.headers(),
        std::time::SystemTime::now(),
    );
    // GraphQL reports failures with a 200, so the headers that explain them are
    // captured before the body consumes the response.
    crate::quota::record(&token.token, reply.headers());
    let exchange = log::Exchange::new(reply.headers());
    let result: Value = response(context, reply)?;
    Ok((result, exchange))
}

/// GitHub's first error message, as display text. Remote text is untrusted:
/// controls and bidirectional overrides are blanked and the length bounded.
pub(super) fn rejection(errors: &Value) -> Option<String> {
    let message = errors.get(0)?.get("message")?.as_str()?;
    let message: String = crate::pull_request::clean(message)
        .trim()
        .chars()
        .take(REJECTION_LIMIT)
        .collect();
    (!message.is_empty()).then_some(message)
}

const REJECTION_LIMIT: usize = 240;

pub(super) fn authorization(token: &SecretString) -> Result<ureq::http::HeaderValue> {
    let mut text = Secret::new(Box::new(String::with_capacity(
        7 + token.expose_secret().len(),
    )));
    text.expose_secret_mut().push_str("Bearer ");
    text.expose_secret_mut().push_str(token.expose_secret());
    let mut header =
        ureq::http::HeaderValue::from_str(text.expose_secret()).map_err(Error::Header)?;
    header.set_sensitive(true);
    Ok(header)
}

/// How long an account waits after GraphQL refused it: until the quota
/// refills when GitHub said, else an hour, within the same bounds as
/// [`pr_cooldown`].
pub(super) fn pause_until(reset: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Duration {
    reset
        .and_then(|reset| (reset - now).to_std().ok())
        .map_or(Duration::from_secs(3600), |wait| {
            wait.clamp(Duration::from_secs(300), Duration::from_secs(86400))
        })
}

pub(super) fn pr_cooldown(
    status: u16,
    headers: &ureq::http::HeaderMap,
    now: std::time::SystemTime,
) -> Option<Duration> {
    if !matches!(status, 401 | 403 | 429) {
        return None;
    }
    let seconds = |name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
    };
    let reset = seconds("x-ratelimit-reset").map(|reset| {
        reset.saturating_sub(
            now.duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        )
    });
    Some(Duration::from_secs(
        seconds("retry-after")
            .into_iter()
            .chain(reset)
            .max()
            .unwrap_or(3600)
            .clamp(300, 86400),
    ))
}

pub(super) fn oauth<T: DeserializeOwned>(
    path: &'static str,
    fields: &[(&str, &str)],
    timeout: Duration,
) -> Result<T> {
    if crate::transport::installed() {
        return Err(Error::Rejected(
            "GitHub sign-in is disabled in demo mode.".to_owned(),
        ));
    }
    // ureq owns form serialization and HTTP/TLS buffers; their copies cannot be
    // zeroized by this module. Never log request fields or response bodies.
    response(
        path,
        agent(&Server::GitHub, timeout)
            .post(format!("https://github.com/login/{path}"))
            .header("User-Agent", "Sheprd")
            .header("Accept", "application/json")
            .send_form(fields.iter().copied())
            .map_err(log::network(path))?,
    )
}
