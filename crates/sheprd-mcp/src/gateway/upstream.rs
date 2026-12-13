//! One initialized upstream session. The stdio worker owns both pipes so that
//! the caller can terminate a stuck child even while a write is blocked.
use super::{
    Auth, Config, Error, Record, Result,
    process::{Group, Supervisor},
};
use crate::{
    MAX_MESSAGE,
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
    sync::mpsc,
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(15);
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
    ) -> Result<Self> {
        r.server.check_command()?;
        let server = &r.server;
        let mut cmd = sheprd_client::new_command(server.command.as_deref().ok_or(Error::Invalid)?);
        cmd.args(&server.args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", sheprd_client::local_path::local_path());
        for name in [
            "HOME",
            "USER",
            "TMPDIR",
            "LANG",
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
                        serde_json::to_writer(&mut stdin, &request)?;
                        stdin.write_all(b"\n")?;
                        stdin.flush()?;
                        if request.get("id").is_none() {
                            return Ok(Value::Null);
                        }
                        let mut bytes = Vec::new();
                        for _ in 0..64 {
                            if line::read(&mut stdout, &mut bytes, MAX_MESSAGE)? != line::Line::Read
                            {
                                return Err(Error::Remote);
                            }
                            let reply: Value = serde_json::from_slice(&bytes)?;
                            if reply.get("method").is_none() && reply["id"] == request["id"] {
                                return Ok(reply);
                            }
                        }
                        Err(Error::Limit)
                    })();
                    let failed = result.is_err();
                    if output.send(result).is_err() || failed {
                        break;
                    }
                }
            })?;
        Ok(process)
    }
    fn send(&self, payload: Value) -> Result<Value> {
        self.send.try_send(payload).map_err(|_| Error::Remote)?;
        let reply = self
            .recv
            .recv_timeout(TIMEOUT)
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
    pub tools: Vec<crate::Tool>,
    pub credential: Option<SavedCredential>,
}
impl Upstream {
    pub fn stopped(&self) -> bool {
        matches!(&self.transport,Transport::Stdio(p) if p.child.stopped())
    }
    pub fn connect(config: &Config, r: &Record, cwd: &Path) -> Result<Self> {
        let credential = config.credential(r, None)?;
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
            Transport::Stdio(Process::start(config, r, cwd, credential.as_ref())?)
        };
        let mut this = Self {
            transport,
            version: String::new(),
            id: 0,
            tools: Vec::new(),
            credential,
        };
        let init = this.request(
            config,
            r,
            "initialize",
            json!({
            "protocolVersion":crate::PROTOCOL_VERSIONS[0],
            "clientInfo":{"name":"sheprd","version":env!("CARGO_PKG_VERSION")},"capabilities":{}
            }),
        )?;
        let version = init["protocolVersion"].as_str().ok_or(Error::Remote)?;
        if !crate::PROTOCOL_VERSIONS.contains(&version) {
            return Err(Error::Remote);
        }
        this.version = version.to_owned();
        this.send(
            r,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )?;
        let mut params = json!({});
        let mut bytes = 0;
        for _ in 0..8 {
            let result = this.request(config, r, "tools/list", params)?;
            for item in result["tools"].as_array().ok_or(Error::Remote)? {
                let Some(name) = item["name"].as_str().filter(|n| r.server.permits(n)) else {
                    continue;
                };
                if !item["inputSchema"].is_object() {
                    continue;
                }
                bytes += serde_json::to_vec(item)?.len();
                if this.tools.len() >= 256 || bytes > MAX_MESSAGE {
                    return Err(Error::Limit);
                }
                this.tools.push(crate::Tool {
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
                break;
            };
            params = json!({"cursor":cursor});
        }
        Ok(this)
    }
    pub fn request(
        &mut self,
        config: &Config,
        r: &Record,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        self.id += 1;
        let payload = json!({"jsonrpc":"2.0","method":method,"id":self.id,"params":params});
        let reply = match self.send(r, &payload) {
            Err(Error::Client(crate::client::Error::Authentication))
                if r.server.auth == Auth::Oauth =>
            {
                self.credential =
                    config.credential(r, self.credential.as_ref().map(super::TokenId::of))?;
                self.send(r, &payload)?
            }
            other => other?,
        };
        if reply["id"] != self.id || reply.get("error").is_some() {
            return Err(Error::Remote);
        }
        reply.get("result").cloned().ok_or(Error::Remote)
    }
    fn send(&mut self, r: &Record, payload: &Value) -> Result<Value> {
        match &mut self.transport {
            Transport::Stdio(child) => child.send(payload.clone()),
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
                let reply = http::response(response, session, &payload["id"])?;
                redact(&reply, self.credential.iter().map(SavedCredential::bearer))?;
                Ok(reply)
            }
        }
    }
}
