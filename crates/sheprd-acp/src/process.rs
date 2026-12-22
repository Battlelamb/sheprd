//! The agent's process: started in its own process group on Unix so that
//! stopping it also stops what it started, such as `npx`'s Node child.

use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, ExitStatus, Stdio},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::Duration,
};

use crate::{Error, Result};

#[cfg(target_os = "linux")]
mod idle;
mod vault;

/// Lines of the agent's standard error kept to explain a failure.
const STDERR_LINES: usize = 20;
const STDERR_LINE: usize = 400;
const POLL: Duration = Duration::from_millis(50);
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(2);

pub(crate) struct Spawned {
    pub input: ChildStdin,
    pub output: ChildStdout,
    pub process: AgentProcess,
}

/// A handle that can stop the agent from any thread.
#[derive(Clone)]
pub(crate) struct AgentProcess {
    child: Arc<Mutex<Leader>>,
    pid: u32,
    stderr: Arc<Mutex<VecDeque<String>>>,
}

/// Only the unreaped leader pins its process group ID. All paths that
/// collect its status retire the right to signal that group under one lock.
enum Leader {
    Owned(Child),
    Reaped(ExitStatus),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn exited(child: &Child) -> rustix::io::Result<bool> {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let flags = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let pid = Pid::from_child(child);
    rustix::io::retry_on_intr(|| waitid(WaitId::Pid(pid), flags)).map(|status| status.is_some())
}

/// The app's sole cleanup owner. Startup errors must reap the exact child it
/// just created, just as a normal chat shutdown does.
pub(crate) struct OwnedAgent(AgentProcess);

impl Drop for OwnedAgent {
    fn drop(&mut self) {
        self.0.stop();
    }
}

pub(crate) fn spawn(
    program: &OsString,
    args: &[OsString],
    env: &[(&str, &str)],
    cwd: &Path,
) -> Result<Spawned> {
    let mut command = sheprd_client::new_command(program);
    // Explicit launch settings and removals below take precedence.
    if let Some(dir) = sheprd_client::local_path::state_dir() {
        vault::inject(&mut command, &dir.join("remote"));
    }
    command
        .args(args)
        .envs(env.iter().copied())
        // Meant for this program alone: a chat the agent starts gets its own.
        .env_remove(sheprd_chat_protocol::SETTINGS_ENV)
        .env_remove(sheprd_chat_protocol::brief::Delegation::ENV)
        .env_remove(sheprd_chat_protocol::EndpointId::CREATOR_ENV)
        .env_remove(sheprd_chat_protocol::EndpointId::TASK_ENV)
        // The terminal's resume token is this chat's: an agent reporting its
        // own resume would replace the chat with its terminal interface.
        .env_remove(crate::resume::TOKEN_ENV)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().map_err(|source| Error::AgentSpawn {
        program: program.to_string_lossy().into_owned(),
        source,
    })?;
    let input = child.stdin.take().ok_or(Error::AgentPipe("input"))?;
    let output = child.stdout.take().ok_or(Error::AgentPipe("output"))?;
    let stderr = Arc::new(Mutex::new(VecDeque::new()));
    if let Some(errors) = child.stderr.take() {
        let tail = Arc::clone(&stderr);
        // Keeps the last lines only; the rest of standard error is discarded so
        // it never draws over the chat view.
        thread::Builder::new()
            .name("acp-stderr".to_owned())
            .spawn(move || {
                for line in BufReader::new(errors).lines() {
                    let Ok(line) = line else { return };
                    let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
                    if tail.len() == STDERR_LINES {
                        tail.pop_front();
                    }
                    tail.push_back(line.chars().take(STDERR_LINE).collect());
                }
            })?;
    }
    Ok(Spawned {
        input,
        output,
        process: AgentProcess {
            pid: child.id(),
            child: Arc::new(Mutex::new(Leader::Owned(child))),
            stderr,
        },
    })
}

impl AgentProcess {
    pub(crate) fn id(&self) -> u32 {
        self.pid
    }

    pub(crate) fn owned(&self) -> OwnedAgent {
        OwnedAgent(self.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Leader> {
        self.child.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Block without the lock so stop can still run. NOWAIT leaves the
    /// leader in place until we have cleaned up tools from a natural exit.
    pub(crate) fn wait(&self) -> std::io::Result<ExitStatus> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
            let pid = match &*self.lock() {
                Leader::Reaped(status) => return Ok(*status),
                Leader::Owned(child) => Pid::from_child(child),
            };
            let flags = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
            if let Ok(Some(_)) = rustix::io::retry_on_intr(|| waitid(WaitId::Pid(pid), flags)) {
                return self.finish();
            }
        }
        self.wait_fallback()
    }

    /// A restricted host may reject blocking waitid. Child::try_wait would
    /// reap the leader and release its group ID before we could stop tools.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn wait_fallback(&self) -> std::io::Result<ExitStatus> {
        #[cfg(target_os = "linux")]
        {
            use rustix::{
                event::{PollFd, PollFlags, poll},
                process::{Pid, PidfdFlags, pidfd_open},
            };
            // Open under the ownership lock, then let stop race the poll.
            let fd = match &*self.lock() {
                Leader::Reaped(status) => return Ok(*status),
                Leader::Owned(child) => pidfd_open(Pid::from_child(child), PidfdFlags::empty()),
            };
            if let Ok(fd) = fd {
                let mut fds = [PollFd::new(&fd, PollFlags::IN)];
                if rustix::io::retry_on_intr(|| poll(&mut fds, None)).is_ok()
                    && fds[0].revents().contains(PollFlags::IN)
                {
                    return self.finish();
                }
            }
        }
        self.poll_exit()
    }

    /// If nonblocking observation also fails, leave ownership intact for
    /// stop instead of reaping early.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn poll_exit(&self) -> std::io::Result<ExitStatus> {
        loop {
            match &*self.lock() {
                Leader::Reaped(status) => return Ok(*status),
                Leader::Owned(child) if exited(child)? => break,
                Leader::Owned(_) => {}
            }
            thread::sleep(POLL);
        }
        self.finish()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn wait_fallback(&self) -> std::io::Result<ExitStatus> {
        loop {
            {
                let mut leader = self.lock();
                match &mut *leader {
                    Leader::Reaped(status) => return Ok(*status),
                    Leader::Owned(child) => {
                        if let Some(status) = child.try_wait()? {
                            *leader = Leader::Reaped(status);
                            return Ok(status);
                        }
                    }
                }
            }
            thread::sleep(POLL);
        }
    }

    /// The last lines the agent wrote to standard error.
    pub(crate) fn stderr_tail(&self) -> Vec<String> {
        self.stderr
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn can_hibernate(&self) -> bool {
        false
    }

    pub(crate) fn stop(&self) {
        let _ = self.finish();
    }

    /// A natural exit and an explicit stop have the same cleanup duty.
    /// Keep the leader locked and unreaped through the last group signal.
    fn finish(&self) -> std::io::Result<ExitStatus> {
        let mut leader = self.lock();
        let child = match &mut *leader {
            Leader::Reaped(status) => return Ok(*status),
            Leader::Owned(child) => child,
        };
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            let group = Pid::from_child(child);
            let _ = kill_process_group(group, Signal::TERM);
            let deadline = std::time::Instant::now() + GRACE;
            while std::time::Instant::now() < deadline {
                // Give the agent time to shut down. Once it exits, finish
                // any tools it left behind before releasing the group ID.
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                {
                    match exited(child) {
                        Ok(true) => break,
                        Err(rustix::io::Errno::CHILD) => {
                            return Err(rustix::io::Errno::CHILD.into());
                        }
                        _ => {}
                    }
                }
                thread::sleep(POLL);
            }
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = child.kill();
        let status = child.wait()?;
        *leader = Leader::Reaped(status);
        Ok(status)
    }
}

// Process groups are a Unix notion; Windows has no test here.
#[cfg(all(test, unix))]
mod tests;
