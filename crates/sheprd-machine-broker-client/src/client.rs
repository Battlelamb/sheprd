//! Blocking client for `sheprd-machine-broker` over its local Unix socket.

#[cfg(unix)]
use crate::protocol::{
    MAX_EXEC_TIMEOUT_MS, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, WireResponse, read_frame,
    write_frame,
};
use crate::{
    Error, Result, paths,
    protocol::{
        AuditEntry, CapacityInfo, ClaimTarget, History, ImageInfo, InstallInfo, LeaseId, LeaseInfo,
        LeasePolicy, MachineInfo, Owner, Reply, Request,
    },
};
use sheprd_machine_protocol::{
    Done, Exec, FrameReply, Hello as AgentHello, MachineButton, MachineModifier, Picture,
    Request as AgentRequest,
};
use std::{path::Path, time::Duration};

#[cfg(unix)]
use std::{net::Shutdown, os::unix::net::UnixStream};

#[cfg(unix)]
const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(unix)]
const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Extra slack added to socket read timeout beyond a request's declared wait.
#[cfg(unix)]
const WAIT_SLACK: Duration = Duration::from_secs(20);

/// Blocking connection to a running `sheprd-machine-broker`.
pub struct Client {
    #[cfg(unix)]
    stream: UnixStream,
    #[cfg(unix)]
    broken: bool,
    #[cfg(unix)]
    write_timeout: Duration,
    #[cfg(unix)]
    read_timeout: Duration,
}

impl Client {
    /// Connects to the default user broker socket (`paths::default_socket_path`).
    pub fn connect_default() -> Result<Self> {
        let path = paths::default_socket_path()?;
        Self::connect(path)
    }

    /// Connects to a broker listening at `path` and verifies that the listening
    /// peer runs as the current user before any request is sent.
    #[cfg(unix)]
    pub fn connect(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let stream = UnixStream::connect(path).map_err(|source| Error::Unavailable {
            path: path.to_owned(),
            source,
        })?;
        verify_same_user(&stream, path)?;
        let mut client = Self {
            stream,
            broken: false,
            write_timeout: DEFAULT_WRITE_TIMEOUT,
            read_timeout: DEFAULT_READ_TIMEOUT,
        };
        client.apply_timeouts(client.read_timeout)?;
        Ok(client)
    }

    /// Connects to a broker listening at `path` (unsupported on non-Unix).
    #[cfg(not(unix))]
    pub fn connect(_path: impl AsRef<Path>) -> Result<Self> {
        Err(Error::Unsupported)
    }

    /// Overrides the default I/O timeouts for subsequent calls.
    #[cfg(unix)]
    pub fn set_timeouts(&mut self, write: Duration, read: Duration) -> Result<()> {
        self.write_timeout = write;
        self.read_timeout = read;
        self.apply_timeouts(read)
    }

    /// Overrides the default I/O timeouts (unsupported on non-Unix).
    #[cfg(not(unix))]
    pub fn set_timeouts(&mut self, _write: Duration, _read: Duration) -> Result<()> {
        Err(Error::Unsupported)
    }

    #[cfg(unix)]
    fn apply_timeouts(&mut self, read_timeout: Duration) -> Result<()> {
        self.stream.set_write_timeout(Some(self.write_timeout))?;
        self.stream.set_read_timeout(Some(read_timeout))?;
        Ok(())
    }

    /// Sends one typed request and returns the broker's typed reply.
    ///
    /// If an exchange fails mid-flight (such as on a read timeout or partial
    /// frame), the connection is closed and marked unusable so a late reply
    /// from the broker can never be consumed by a subsequent call.
    #[cfg(unix)]
    pub fn call(&mut self, request: &Request) -> Result<Reply> {
        if self.broken {
            return Err(Error::Protocol(
                "connection closed after an earlier incomplete exchange; reconnect",
            ));
        }
        let call_read_timeout = self.read_timeout.max(request_timeout(request));
        self.apply_timeouts(call_read_timeout)?;
        // Mark broken before writing; only a complete response frame restores it.
        self.broken = true;
        let mut writer = UnixWriter {
            stream: &self.stream,
            timeout: self.write_timeout,
        };
        if let Err(error) = write_frame(&mut writer, request, MAX_REQUEST_BYTES) {
            let _ = self.stream.shutdown(Shutdown::Both);
            return Err(error);
        }
        let response: WireResponse = match read_frame(&self.stream, MAX_RESPONSE_BYTES) {
            Ok(response) => response,
            Err(error) => {
                let _ = self.stream.shutdown(Shutdown::Both);
                return Err(error);
            }
        };
        self.broken = false;
        response.into_result()
    }

    /// Sends one typed request (unsupported on non-Unix).
    #[cfg(not(unix))]
    pub fn call(&mut self, _request: &Request) -> Result<Reply> {
        Err(Error::Unsupported)
    }

    pub fn hello(&mut self, client: Owner) -> Result<(u32, String, String)> {
        client.validate()?;
        match self.call(&Request::Hello {
            client,
            knows_paused: true,
        })? {
            Reply::Hello {
                protocol,
                broker_version,
                boot_id,
            } => Ok((protocol, broker_version, boot_id)),
            _ => Err(Error::Protocol("expected hello reply")),
        }
    }

    pub fn status(&mut self) -> Result<(Vec<MachineInfo>, Vec<ImageInfo>, CapacityInfo)> {
        match self.call(&Request::Status)? {
            Reply::Status {
                machines,
                images,
                capacity,
                ..
            } => Ok((machines, images, capacity)),
            _ => Err(Error::Protocol("expected status reply")),
        }
    }

    /// Starts making a Linux desktop machine; `None` picks a free name and
    /// the default image. Returns the install as it starts.
    pub fn create_linux(
        &mut self,
        owner: Owner,
        name: Option<String>,
        image: Option<String>,
    ) -> Result<InstallInfo> {
        owner.validate()?;
        match self.call(&Request::CreateLinux { owner, name, image })? {
            Reply::Install {
                install: Some(install),
            } => Ok(install),
            _ => Err(Error::Protocol("expected install reply")),
        }
    }

    /// Starts making a Mac from Apple's newest macOS; `None` picks a free
    /// name. Returns the install as it starts.
    pub fn create_macos(&mut self, owner: Owner, name: Option<String>) -> Result<InstallInfo> {
        owner.validate()?;
        match self.call(&Request::CreateMacos { owner, name })? {
            Reply::Install {
                install: Some(install),
            } => Ok(install),
            _ => Err(Error::Protocol("expected install reply")),
        }
    }

    /// Stops the running install, or clears a failed one. Returns what is
    /// left: a stopping install until its worker notices, otherwise `None`.
    pub fn cancel_install(&mut self, owner: Owner) -> Result<Option<InstallInfo>> {
        owner.validate()?;
        match self.call(&Request::CancelInstall { owner })? {
            Reply::Install { install } => Ok(install),
            _ => Err(Error::Protocol("expected install reply")),
        }
    }

    pub fn list_machines(&mut self) -> Result<Vec<MachineInfo>> {
        match self.call(&Request::ListMachines)? {
            Reply::Machines { machines } => Ok(machines),
            _ => Err(Error::Protocol("expected machines reply")),
        }
    }

    pub fn list_images(&mut self) -> Result<Vec<ImageInfo>> {
        match self.call(&Request::ListImages)? {
            Reply::Images { images } => Ok(images),
            _ => Err(Error::Protocol("expected images reply")),
        }
    }

    pub fn capacity(&mut self) -> Result<CapacityInfo> {
        match self.call(&Request::Capacity)? {
            Reply::Capacity { capacity } => Ok(capacity),
            _ => Err(Error::Protocol("expected capacity reply")),
        }
    }

    pub fn claim(
        &mut self,
        target: ClaimTarget,
        owner: Owner,
        policy: LeasePolicy,
    ) -> Result<LeaseInfo> {
        owner.validate()?;
        match self.call(&Request::Claim {
            target,
            owner,
            policy,
        })? {
            Reply::Claimed { lease } => Ok(lease),
            _ => Err(Error::Protocol("expected claimed reply")),
        }
    }

    /// Claims a machine and wraps the lease in an RAII [`LeaseGuard`] that
    /// best-effort releases on drop.
    pub fn claim_guard(
        &mut self,
        target: ClaimTarget,
        owner: Owner,
        policy: LeasePolicy,
    ) -> Result<LeaseGuard<'_>> {
        let lease = self.claim(target, owner, policy)?;
        Ok(LeaseGuard {
            client: self,
            lease: Some(lease),
        })
    }

    pub fn renew(&mut self, lease_id: &LeaseId, ttl_seconds: Option<u64>) -> Result<LeaseInfo> {
        match self.call(&Request::Renew {
            lease_id: lease_id.clone(),
            ttl_seconds,
        })? {
            Reply::Renewed { lease } => Ok(lease),
            _ => Err(Error::Protocol("expected renewed reply")),
        }
    }

    /// Asks whether `lease_id` may act on its machine right now.
    pub fn check_lease(&mut self, lease_id: &LeaseId) -> Result<LeaseInfo> {
        match self.call(&Request::CheckLease {
            lease_id: lease_id.clone(),
        })? {
            Reply::Holds { lease } => Ok(lease),
            _ => Err(Error::Protocol("expected holds reply")),
        }
    }

    /// Releases `lease_id`, returning `(machine_name, deleted)`.
    pub fn release(&mut self, lease_id: &LeaseId) -> Result<(String, bool)> {
        match self.call(&Request::Release {
            lease_id: lease_id.clone(),
        })? {
            Reply::Released { machine, deleted } => Ok((machine, deleted)),
            _ => Err(Error::Protocol("expected released reply")),
        }
    }

    pub fn take_over(
        &mut self,
        machine: impl Into<String>,
        owner: Owner,
        ttl_seconds: Option<u64>,
    ) -> Result<LeaseInfo> {
        self.take_over_with_options(machine, owner, ttl_seconds, false, false)
    }

    /// Takes the machine from an agent for a while: the agent's lease waits,
    /// and resumes on [`Self::hand_back`] or when this lease ends.
    pub fn take_over_parking(
        &mut self,
        machine: impl Into<String>,
        owner: Owner,
        ttl_seconds: Option<u64>,
    ) -> Result<LeaseInfo> {
        self.take_over_with_options(machine, owner, ttl_seconds, false, true)
    }

    /// Preempts any active driver on `machine` as a human caller and promotes
    /// any broker-created disposable clone to persistent so lease expiry or
    /// release will never delete its disk or saved state.
    pub fn take_over_preserving(
        &mut self,
        machine: impl Into<String>,
        owner: Owner,
        ttl_seconds: Option<u64>,
    ) -> Result<LeaseInfo> {
        self.take_over_with_options(machine, owner, ttl_seconds, true, false)
    }

    /// Takes `machine` over, saying what stands: `keep_machine` makes a
    /// temporary clone permanent, `keep_driver` lets an agent wait for it.
    pub fn take_over_with_options(
        &mut self,
        machine: impl Into<String>,
        owner: Owner,
        ttl_seconds: Option<u64>,
        keep_machine: bool,
        keep_driver: bool,
    ) -> Result<LeaseInfo> {
        owner.validate()?;
        match self.call(&Request::TakeOver {
            machine: machine.into(),
            owner,
            ttl_seconds,
            keep_machine,
            keep_driver,
        })? {
            Reply::Claimed { lease } => Ok(lease),
            _ => Err(Error::Protocol("expected claimed reply")),
        }
    }

    /// Returns the machine to the agent waiting for it, as `(machine, agent)`.
    pub fn hand_back(&mut self, lease_id: &LeaseId) -> Result<(String, Owner)> {
        match self.call(&Request::HandBack {
            lease_id: lease_id.clone(),
        })? {
            Reply::HandedBack { machine, owner } => Ok((machine, owner)),
            _ => Err(Error::Protocol("expected handed_back reply")),
        }
    }

    /// Who used which machine between two times (Unix milliseconds).
    pub fn history(
        &mut self,
        since_ms: Option<u64>,
        until_ms: Option<u64>,
        limit: Option<u32>,
    ) -> Result<History> {
        match self.call(&Request::History {
            since_ms,
            until_ms,
            limit,
        })? {
            Reply::History { history } => Ok(history),
            _ => Err(Error::Protocol("expected history reply")),
        }
    }

    pub fn pause_for_human(
        &mut self,
        lease_id: &LeaseId,
        reason: impl Into<String>,
    ) -> Result<LeaseInfo> {
        match self.call(&Request::PauseForHuman {
            lease_id: lease_id.clone(),
            reason: reason.into(),
        })? {
            Reply::PausedForHuman { lease } => Ok(lease),
            _ => Err(Error::Protocol("expected paused_for_human reply")),
        }
    }

    pub fn handoff(
        &mut self,
        lease_id: &LeaseId,
        to: Owner,
        ttl_seconds: Option<u64>,
    ) -> Result<LeaseInfo> {
        to.validate()?;
        match self.call(&Request::Handoff {
            lease_id: lease_id.clone(),
            to,
            ttl_seconds,
        })? {
            Reply::Claimed { lease } => Ok(lease),
            _ => Err(Error::Protocol("expected claimed reply")),
        }
    }

    pub fn watch(
        &mut self,
        machine: impl Into<String>,
        owner: Owner,
        ttl_seconds: Option<u64>,
    ) -> Result<LeaseInfo> {
        owner.validate()?;
        match self.call(&Request::Watch {
            machine: machine.into(),
            owner,
            ttl_seconds,
        })? {
            Reply::Watched { lease } => Ok(lease),
            _ => Err(Error::Protocol("expected watched reply")),
        }
    }

    pub fn start(&mut self, lease_id: &LeaseId) -> Result<MachineInfo> {
        match self.call(&Request::Start {
            lease_id: lease_id.clone(),
        })? {
            Reply::Machine { machine } => Ok(machine),
            _ => Err(Error::Protocol("expected machine reply")),
        }
    }

    pub fn suspend(&mut self, lease_id: &LeaseId) -> Result<MachineInfo> {
        match self.call(&Request::Suspend {
            lease_id: lease_id.clone(),
        })? {
            Reply::Machine { machine } => Ok(machine),
            _ => Err(Error::Protocol("expected machine reply")),
        }
    }

    pub fn stop(&mut self, lease_id: &LeaseId, force: bool) -> Result<MachineInfo> {
        match self.call(&Request::Stop {
            lease_id: lease_id.clone(),
            force,
        })? {
            Reply::Machine { machine } => Ok(machine),
            _ => Err(Error::Protocol("expected machine reply")),
        }
    }

    pub fn snapshot(&mut self, lease_id: &LeaseId, image: impl Into<String>) -> Result<ImageInfo> {
        match self.call(&Request::Snapshot {
            lease_id: lease_id.clone(),
            image: image.into(),
        })? {
            Reply::Image { image } => Ok(image),
            _ => Err(Error::Protocol("expected image reply")),
        }
    }

    pub fn fork(
        &mut self,
        lease_id: &LeaseId,
        name: impl Into<String>,
        owner: Owner,
        ttl_seconds: Option<u64>,
    ) -> Result<LeaseInfo> {
        owner.validate()?;
        match self.call(&Request::Fork {
            lease_id: lease_id.clone(),
            name: name.into(),
            owner,
            ttl_seconds,
        })? {
            Reply::Claimed { lease } => Ok(lease),
            _ => Err(Error::Protocol("expected claimed reply")),
        }
    }

    pub fn agent_raw(
        &mut self,
        lease_id: &LeaseId,
        request: AgentRequest,
    ) -> Result<serde_json::Value> {
        match self.call(&Request::Agent {
            lease_id: lease_id.clone(),
            request,
        })? {
            Reply::Agent { payload } => Ok(payload),
            _ => Err(Error::Protocol("expected agent reply")),
        }
    }

    pub fn agent_hello(&mut self, lease_id: &LeaseId) -> Result<AgentHello> {
        let value = self.agent_raw(lease_id, AgentRequest::Hello)?;
        Ok(sheprd_machine_protocol::parse_value(value)?)
    }

    pub fn agent_exec(
        &mut self,
        lease_id: &LeaseId,
        argv: Vec<String>,
        cwd: Option<String>,
        timeout_ms: u64,
    ) -> Result<Exec> {
        let value = self.agent_raw(
            lease_id,
            AgentRequest::Exec {
                argv,
                cwd,
                timeout_ms,
            },
        )?;
        Ok(sheprd_machine_protocol::parse_value(value)?)
    }

    pub fn agent_screenshot(&mut self, lease_id: &LeaseId) -> Result<Picture> {
        let value = self.agent_raw(lease_id, AgentRequest::Screenshot)?;
        Ok(sheprd_machine_protocol::parse_value(value)?)
    }

    pub fn agent_frame(
        &mut self,
        lease_id: &LeaseId,
        width: u32,
        quality: u8,
        since: Option<String>,
    ) -> Result<FrameReply> {
        let value = self.agent_raw(
            lease_id,
            AgentRequest::Frame {
                width,
                quality,
                since,
            },
        )?;
        Ok(sheprd_machine_protocol::parse_value(value)?)
    }

    pub fn agent_click(
        &mut self,
        lease_id: &LeaseId,
        x: u32,
        y: u32,
        button: MachineButton,
        count: u8,
    ) -> Result<()> {
        let value = self.agent_raw(
            lease_id,
            AgentRequest::Click {
                x,
                y,
                button,
                count,
            },
        )?;
        let Done {} = sheprd_machine_protocol::parse_value(value)?;
        Ok(())
    }

    pub fn agent_scroll(
        &mut self,
        lease_id: &LeaseId,
        x: u32,
        y: u32,
        delta_x: i32,
        delta_y: i32,
    ) -> Result<()> {
        let value = self.agent_raw(
            lease_id,
            AgentRequest::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            },
        )?;
        let Done {} = sheprd_machine_protocol::parse_value(value)?;
        Ok(())
    }

    pub fn agent_drag(
        &mut self,
        lease_id: &LeaseId,
        from_x: u32,
        from_y: u32,
        to_x: u32,
        to_y: u32,
        button: MachineButton,
    ) -> Result<()> {
        let value = self.agent_raw(
            lease_id,
            AgentRequest::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
                button,
            },
        )?;
        let Done {} = sheprd_machine_protocol::parse_value(value)?;
        Ok(())
    }

    pub fn agent_move(&mut self, lease_id: &LeaseId, x: u32, y: u32) -> Result<()> {
        let value = self.agent_raw(lease_id, AgentRequest::Move { x, y })?;
        let Done {} = sheprd_machine_protocol::parse_value(value)?;
        Ok(())
    }

    pub fn agent_type(&mut self, lease_id: &LeaseId, text: impl Into<String>) -> Result<()> {
        let value = self.agent_raw(lease_id, AgentRequest::Type { text: text.into() })?;
        let Done {} = sheprd_machine_protocol::parse_value(value)?;
        Ok(())
    }

    pub fn agent_key(
        &mut self,
        lease_id: &LeaseId,
        key: impl Into<String>,
        modifiers: Vec<MachineModifier>,
    ) -> Result<()> {
        let value = self.agent_raw(
            lease_id,
            AgentRequest::Key {
                key: key.into(),
                modifiers,
            },
        )?;
        let Done {} = sheprd_machine_protocol::parse_value(value)?;
        Ok(())
    }

    /// Preempts all active non-human driver leases and queued non-human
    /// waiters (human callers only), returning the affected machine names.
    pub fn emergency_disconnect(
        &mut self,
        owner: Owner,
        reason: Option<String>,
    ) -> Result<Vec<String>> {
        owner.validate()?;
        match self.call(&Request::EmergencyDisconnect { owner, reason })? {
            Reply::Disconnected { preempted } => Ok(preempted),
            _ => Err(Error::Protocol("expected disconnected reply")),
        }
    }

    pub fn audit(&mut self, since: Option<u64>, limit: Option<u32>) -> Result<Vec<AuditEntry>> {
        match self.call(&Request::Audit { since, limit })? {
            Reply::Audit { entries } => Ok(entries),
            _ => Err(Error::Protocol("expected audit reply")),
        }
    }
}

/// RAII wrapper around an active lease that releases it on drop unless
/// explicitly released or detached via [`Self::into_info`].
pub struct LeaseGuard<'a> {
    client: &'a mut Client,
    lease: Option<LeaseInfo>,
}

impl LeaseGuard<'_> {
    pub fn info(&self) -> Option<&LeaseInfo> {
        self.lease.as_ref()
    }

    pub fn lease_id(&self) -> Option<&LeaseId> {
        self.lease.as_ref().map(|lease| &lease.lease_id)
    }

    pub fn client(&mut self) -> &mut Client {
        self.client
    }

    /// Explicitly releases the lease and returns `(machine_name, deleted)`.
    pub fn release(mut self) -> Result<(String, bool)> {
        let Some(lease) = self.lease.take() else {
            return Err(Error::Protocol("lease already released"));
        };
        self.client.release(&lease.lease_id)
    }

    /// Detaches the lease without releasing it on drop.
    pub fn into_info(mut self) -> Option<LeaseInfo> {
        self.lease.take()
    }
}

impl Drop for LeaseGuard<'_> {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            let _ = self.client.release(&lease.lease_id);
        }
    }
}

#[cfg(unix)]
fn request_timeout(request: &Request) -> Duration {
    match request {
        Request::Claim { policy, .. } if policy.clamped_wait() > 0 => {
            Duration::from_secs(policy.clamped_wait()) + WAIT_SLACK
        }
        Request::Agent { request, .. } => {
            let extra = match request {
                AgentRequest::Exec { timeout_ms, .. } => {
                    Duration::from_millis((*timeout_ms).min(MAX_EXEC_TIMEOUT_MS))
                }
                other => other.posting_time(),
            };
            extra + WAIT_SLACK
        }
        Request::Start { .. }
        | Request::Suspend { .. }
        | Request::Stop { .. }
        | Request::Snapshot { .. }
        | Request::CreateMachine { .. }
        | Request::DeleteMachine { .. }
        | Request::DeleteImage { .. }
        | Request::Fork { .. } => Duration::from_secs(120),
        _ => Duration::ZERO,
    }
}

/// Unix socket writer that avoids macOS's `EBADF` bug on blocking writes larger
/// than the kernel's first socket buffer by polling non-blocking writes.
#[cfg(unix)]
struct UnixWriter<'a> {
    stream: &'a UnixStream,
    timeout: Duration,
}

#[cfg(unix)]
impl std::io::Write for UnixWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }

    #[cfg(target_os = "macos")]
    fn write_all(&mut self, mut buf: &[u8]) -> std::io::Result<()> {
        use std::time::Instant;
        self.stream.set_nonblocking(true)?;
        let start = Instant::now();
        let result = loop {
            if buf.is_empty() {
                break Ok(());
            }
            let left = self.timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                break Err(std::io::ErrorKind::TimedOut.into());
            }
            match self.stream.write(buf) {
                Ok(0) => break Err(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => buf = &buf[n..],
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(left.min(Duration::from_millis(1)));
                }
                Err(error) => break Err(error),
            }
        };
        let _ = self.stream.set_nonblocking(false);
        result
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = self.timeout;
        self.stream.flush()
    }
}

#[cfg(unix)]
fn verify_same_user(stream: &UnixStream, path: &Path) -> Result<()> {
    let expected = nix::unistd::geteuid();
    let actual = peer_uid(stream).map_err(|source| Error::Unavailable {
        path: path.to_owned(),
        source: std::io::Error::from_raw_os_error(source as i32),
    })?;
    if actual != expected {
        return Err(Error::UntrustedPeer {
            path: path.to_owned(),
        });
    }
    Ok(())
}

#[cfg(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
fn peer_uid(stream: &UnixStream) -> nix::Result<nix::unistd::Uid> {
    nix::unistd::getpeereid(stream).map(|(uid, _)| uid)
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> nix::Result<nix::unistd::Uid> {
    use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
    getsockopt(stream, PeerCredentials).map(|cred| nix::unistd::Uid::from_raw(cred.uid()))
}

#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))
))]
fn peer_uid(_stream: &UnixStream) -> nix::Result<nix::unistd::Uid> {
    // Fail closed when the platform cannot verify the listening peer's UID.
    Err(nix::errno::Errno::ENOTSUP)
}

#[cfg(all(test, unix))]
mod tests;
