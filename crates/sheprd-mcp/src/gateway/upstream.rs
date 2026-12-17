//! One initialized upstream session. Separate pipe workers see notifications
//! while idle and let the caller terminate a stuck child during a blocked write.
use super::{
    Auth, Config, Error, Record, Result,
    process::{Group, Supervisor},
};
use crate::{
    MAX_GATEWAY_MESSAGE, MAX_MESSAGE,
    client::{SavedCredential, http},
    line,
};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufReader, Write},
    path::Path,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(15);
/// Cold `npx` launches (for example `@playwright/mcp` or `@browsermcp/mcp`)
/// may download packages on first run before replying to `initialize`.
const STDIO_INIT_TIMEOUT: Duration = Duration::from_secs(60);
/// Browser automation tool calls (navigation, screenshots, waits) routinely
/// take longer than an HTTP metadata query.
const STDIO_CALL_TIMEOUT: Duration = Duration::from_secs(30);
const HTTP_TOOL_TTL: Duration = Duration::from_secs(60);

fn observe(message: &Value, changes: &AtomicU64) {
    if message.get("id").is_none() && message["method"] == "notifications/tools/list_changed" {
        changes.fetch_add(1, Ordering::Relaxed);
    }
}

struct Process {
    child: Supervisor,
    send: mpsc::SyncSender<Value>,
    recv: mpsc::Receiver<Result<Value>>,
    secrets: BTreeMap<String, SecretString>,
}
impl Process {
    fn start(
        config: &Config,
        r: &Record,
        cwd: &Path,
        credential: Option<&SavedCredential>,
        changes: Arc<AtomicU64>,
    ) -> Result<Self> {
        r.server.check_command()?;
        let server = &r.server;
        let path = sheprd_client::local_path::local_path();
        let raw_command = server.command.as_deref().ok_or(Error::Invalid)?;
        // On Windows, bare `npx` (e.g. synced from macOS/Linux) needs `.cmd`/`.exe`
        // resolution so `CreateProcessW` launches the wrapper cleanly.
        #[cfg(windows)]
        let resolved = if Path::new(raw_command).components().count() == 1 {
            super::presets::resolve_command_in(raw_command, &path)
        } else {
            None
        };
        #[cfg(windows)]
        let mut cmd = match &resolved {
            Some(found) => sheprd_client::new_command(found),
            None => sheprd_client::new_command(raw_command),
        };
        #[cfg(not(windows))]
        let mut cmd = sheprd_client::new_command(raw_command);
        cmd.args(&server.args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", &path);
        for name in [
            "HOME",
            "USER",
            "TMPDIR",
            "LANG",
            "DISPLAY",
            "XAUTHORITY",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "USERPROFILE",
            "SystemRoot",
            "TEMP",
            "APPDATA",
            "LOCALAPPDATA",
        ] {
            if let Some(v) = std::env::var_os(name) {
                cmd.env(name, v);
            }
        }
        cmd.envs(&server.env);
        let secrets: BTreeMap<String, SecretString> = match credential {
            Some(cred) => serde_json::from_str(cred.bearer().expose_secret())?,
            None => BTreeMap::new(),
        };
        for name in &server.secret_env {
            cmd.env(
                name,
                secrets.get(name).ok_or(Error::SignIn)?.expose_secret(),
            );
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Sign-out cannot race the gap between reading the secret and spawning.
        let _lock = config.lock("mcp.lock")?;
        let current = config.read()?;
        if current.find(&server.name)? != r || !current.trusted(r) || !server.enabled {
            return Err(Error::Changed);
        }
        let lease = if let Some(saved) = credential {
            let (_, vault) = config.vault()?;
            if vault
                .get(&r.key()?)
                .is_none_or(|now| now.bearer().expose_secret() != saved.bearer().expose_secret())
            {
                return Err(Error::SignIn);
            }
            Some(config.lease(r.id)?)
        } else {
            None
        };
        let mut group = Group::spawn(cmd)?;
        let (mut stdin, stdout) = group.take_pipes()?;
        let mut stdout = BufReader::new(stdout);
        let child = group.supervise(lease)?;
        // Only one request is outstanding. Ignore unrelated responses without
        // letting them block the reader or satisfy a future request.
        let pending = Arc::new(AtomicU64::new(0));
        let expected = Arc::clone(&pending);
        let (replies, responses) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("mcp-upstream-reader".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                loop {
                    let result = (|| -> Result<Value> {
                        for _ in 0..64 {
                            if line::read(&mut stdout, &mut bytes, MAX_GATEWAY_MESSAGE)?
                                != line::Line::Read
                            {
                                return Err(Error::Remote);
                            }
                            let message: Value = serde_json::from_slice(&bytes)?;
                            if message.get("method").is_none()
                                && let Some(id) = message["id"].as_u64().filter(|id| *id != 0)
                                && expected
                                    .compare_exchange(id, 0, Ordering::Relaxed, Ordering::Relaxed)
                                    .is_ok()
                            {
                                return Ok(message);
                            }
                            observe(&message, &changes);
                        }
                        Err(Error::Limit)
                    })();
                    let failed = result.is_err();
                    if replies.send(result).is_err() || failed {
                        break;
                    }
                }
            })?;
        let (send, input) = mpsc::sync_channel::<Value>(1);
        let (output, recv) = mpsc::sync_channel(1);
        let process = Self {
            child,
            send,
            recv,
            secrets,
        };
        std::thread::Builder::new()
            .name("mcp-upstream".into())
            .spawn(move || {
                for request in input {
                    let result = (|| -> Result<Value> {
                        pending.store(request["id"].as_u64().unwrap_or(0), Ordering::Relaxed);
                        serde_json::to_writer(&mut stdin, &request)?;
                        stdin.write_all(b"\n")?;
                        stdin.flush()?;
                        if request.get("id").is_none() {
                            return Ok(Value::Null);
                        }
                        responses.recv().map_err(|_| Error::Remote)?
                    })();
                    let failed = result.is_err();
                    if output.send(result).is_err() || failed {
                        break;
                    }
                }
            })?;
        Ok(process)
    }
    fn send(&self, payload: Value, timeout: Duration) -> Result<Value> {
        self.send.try_send(payload).map_err(|_| Error::Remote)?;
        let reply = self
            .recv
            .recv_timeout(timeout)
            .map_err(|_| Error::Timeout)??;
        redact(&reply, self.secrets.values())?;
        Ok(reply)
    }
}
fn redact<'a>(reply: &Value, secrets: impl Iterator<Item = &'a SecretString>) -> Result<()> {
    let text = serde_json::to_string(reply)?;
    for secret in secrets {
        let quoted = serde_json::to_string(secret.expose_secret())?;
        if text.contains(&quoted[1..quoted.len() - 1]) {
            return Err(Error::Remote);
        }
    }
    Ok(())
}
enum Transport {
    Http {
        agent: ureq::Agent,
        session: Option<String>,
    },
    Stdio(Process),
}
pub(super) struct Upstream {
    transport: Transport,
    version: String,
    id: u64,
    changes: Arc<AtomicU64>,
    listed: u64,
    http_refresh_at: Option<Instant>,
    pub tools: Vec<crate::Tool>,
    pub credential: Option<SavedCredential>,
}
impl Upstream {
    pub fn stopped(&self) -> bool {
        matches!(&self.transport,Transport::Stdio(p) if p.child.stopped())
    }
    pub fn connect(config: &Config, r: &Record, cwd: &Path) -> Result<Self> {
        let credential = config.credential(r, None)?;
        let changes = Arc::default();
        let transport = if r.server.url.is_some() {
            Transport::Http {
                agent: if r.server.auth == Auth::Oauth {
                    crate::client::oauth::agent(r.server.url.as_deref(), true)?
                } else {
                    http::build_agent(true, TIMEOUT)
                },
                session: None,
            }
        } else {
            Transport::Stdio(Process::start(
                config,
                r,
                cwd,
                credential.as_ref(),
                Arc::clone(&changes),
            )?)
        };
        let mut this = Self {
            transport,
            version: String::new(),
            id: 0,
            changes,
            listed: 0,
            http_refresh_at: None,
            tools: Vec::new(),
            credential,
        };
        let init = this.request_with_timeout(
            config,
            r,
            "initialize",
            json!({
            "protocolVersion":crate::PROTOCOL_VERSIONS[0],
            "clientInfo":{"name":"sheprd","version":env!("CARGO_PKG_VERSION")},"capabilities":{}
            }),
            STDIO_INIT_TIMEOUT,
        )?;
        let version = init["protocolVersion"].as_str().ok_or(Error::Remote)?;
        if !crate::PROTOCOL_VERSIONS.contains(&version) {
            return Err(Error::Remote);
        }
        this.version = version.to_owned();
        this.send(
            r,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            STDIO_CALL_TIMEOUT,
        )?;
        this.refresh(config, r)?;
        Ok(this)
    }

    pub(super) fn watch(&self) -> (Arc<AtomicU64>, u64) {
        (self.changes.clone(), self.listed)
    }

    pub(super) fn stale(&self) -> bool {
        self.changes.load(Ordering::Relaxed) != self.listed
    }

    // HTTP has no idle reader. Revalidate on demand under the shared
    // session lock, even if the server never notified us on a POST.
    pub(super) fn refresh_due(&self, now: Instant) -> bool {
        self.stale() || self.http_refresh_at.is_some_and(|deadline| now >= deadline)
    }

    pub(super) fn refresh(&mut self, config: &Config, r: &Record) -> Result<()> {
        // A notification racing any page must also invalidate this listing.
        let version = self.changes.load(Ordering::Relaxed);
        let mut tools = Vec::new();
        let mut params = json!({});
        let mut bytes = 0;
        for _ in 0..8 {
            let result = self.request(config, r, "tools/list", params)?;
            for item in result["tools"].as_array().ok_or(Error::Remote)? {
                let Some(name) = item["name"].as_str().filter(|n| r.server.permits(n)) else {
                    continue;
                };
                if !item["inputSchema"].is_object() {
                    continue;
                }
                bytes += serde_json::to_vec(item)?.len();
                if tools.len() >= 256 || bytes > MAX_MESSAGE {
                    return Err(Error::Limit);
                }
                tools.push(crate::Tool {
                    name: format!("{}__{name}", r.server.name),
                    description: format!(
                        "[{}] {}",
                        r.server.name,
                        item["description"].as_str().unwrap_or(name)
                    ),
                    title: item["title"].as_str().map(String::from),
                    input_schema: item["inputSchema"].clone(),
                    annotations: None,
                });
            }
            let Some(cursor) = result["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                self.tools = tools;
                self.listed = version;
                if matches!(self.transport, Transport::Http { .. }) {
                    self.http_refresh_at = Some(Instant::now() + HTTP_TOOL_TTL);
                }
                return Ok(());
            };
            params = json!({"cursor":cursor});
        }
        Err(Error::Limit)
    }
    pub fn request(
        &mut self,
        config: &Config,
        r: &Record,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        self.request_with_timeout(config, r, method, params, STDIO_CALL_TIMEOUT)
    }
    fn request_with_timeout(
        &mut self,
        config: &Config,
        r: &Record,
        method: &str,
        params: Value,
        stdio_timeout: Duration,
    ) -> Result<Value> {
        self.id += 1;
        let payload = json!({"jsonrpc":"2.0","method":method,"id":self.id,"params":params});
        let reply = match self.send(r, &payload, stdio_timeout) {
            Err(Error::Client(crate::client::Error::Authentication))
                if r.server.auth == Auth::Oauth =>
            {
                self.credential =
                    config.credential(r, self.credential.as_ref().map(super::TokenId::of))?;
                // The replacement grant can expose a different inventory.
                self.changes.fetch_add(1, Ordering::Relaxed);
                self.send(r, &payload, stdio_timeout)?
            }
            other => other?,
        };
        if reply["id"] != self.id || reply.get("error").is_some() {
            return Err(Error::Remote);
        }
        reply.get("result").cloned().ok_or(Error::Remote)
    }
    fn send(&mut self, r: &Record, payload: &Value, stdio_timeout: Duration) -> Result<Value> {
        match &mut self.transport {
            Transport::Stdio(child) => child.send(payload.clone(), stdio_timeout),
            Transport::Http { agent, session } => {
                let mut headers = Vec::new();
                let bearer;
                if let Some(credential) = &self.credential {
                    let secret = credential.bearer().expose_secret();
                    super::credentials::check(secret)?;
                    if let Some(header) = r.server.header.as_deref() {
                        headers.push((header, secret))
                    } else {
                        bearer = format!("Bearer {secret}");
                        headers.push(("Authorization", &bearer));
                    }
                }
                if !self.version.is_empty() {
                    headers.push(("MCP-Protocol-Version", &self.version));
                }
                let response = http::post(
                    agent,
                    r.server.url.as_deref().ok_or(Error::Invalid)?,
                    session.as_deref(),
                    &headers,
                    payload,
                )?;
                if payload.get("id").is_none() && response.status().is_success() {
                    return Ok(Value::Null);
                }
                let reply =
                    http::response_with_events(response, session, &payload["id"], |message| {
                        observe(message, &self.changes);
                    })?;
                redact(&reply, self.credential.iter().map(SavedCredential::bearer))?;
                Ok(reply)
            }
        }
    }
}
