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
    child: Arc<Mutex<Child>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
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
    command
        .args(args)
        .envs(env.iter().copied())
        // Meant for this program alone: a chat the agent starts gets its own.
        .env_remove(sheprd_chat_protocol::SETTINGS_ENV)
        .env_remove(sheprd_chat_protocol::brief::Delegation::ENV)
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
            child: Arc::new(Mutex::new(child)),
            stderr,
        },
    })
}

impl AgentProcess {
    pub(crate) fn id(&self) -> u32 {
        self.lock().id()
    }

    pub(crate) fn owned(&self) -> OwnedAgent {
        OwnedAgent(self.clone())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Child> {
        self.child.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait without holding the child lock: stop must still be able to signal
    /// and reap it. NOWAIT leaves the status for Child to collect and cache,
    /// even when stop wins the race to reap it.
    pub(crate) fn wait(&self) -> std::io::Result<ExitStatus> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
            let pid = {
                let mut child = self.lock();
                if let Some(status) = child.try_wait()? {
                    return Ok(status);
                }
                Pid::from_child(&child)
            };
            let flags = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
            match rustix::io::retry_on_intr(|| waitid(WaitId::Pid(pid), flags)) {
                Ok(Some(_)) | Err(rustix::io::Errno::CHILD) => return self.lock().wait(),
                // A host may restrict waitid but still allow waitpid.
                _ => {}
            }
        }
        loop {
            if let Some(status) = self.lock().try_wait()? {
                return Ok(status);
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

    /// The startup guard can outlive a reaped agent by days. Its numeric
    /// process group is ours only while we still own the unreaped leader.
    fn running(&self) -> Option<std::sync::MutexGuard<'_, Child>> {
        let mut child = self.lock();
        match child.try_wait() {
            Ok(None) => Some(child),
            _ => None,
        }
    }

    /// Keep the child locked until the final signal so neither the waiter
    /// nor another stop can reap it and release its PID in the meantime.
    pub(crate) fn stop(&self) {
        let Some(mut child) = self.running() else {
            return;
        };
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            let group = Pid::from_child(&child);
            let _ = kill_process_group(group, Signal::TERM);
            let deadline = std::time::Instant::now() + GRACE;
            while std::time::Instant::now() < deadline {
                // Give the agent time to shut down. Once it exits, finish
                // any tools it left behind before releasing the group ID.
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                {
                    use rustix::process::{WaitId, WaitIdOptions, waitid};
                    let flags =
                        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
                    match waitid(WaitId::Pid(group), flags) {
                        Ok(Some(_)) => break,
                        Err(rustix::io::Errno::CHILD) => return,
                        _ => {}
                    }
                }
                thread::sleep(POLL);
            }
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

// Process groups are a Unix notion; Windows has no test here.
#[cfg(all(test, unix))]
mod tests;
