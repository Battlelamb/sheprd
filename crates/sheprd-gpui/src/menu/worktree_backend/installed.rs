//! One read-only check for the selected worktree destination. Never start a
//! daemon or an agent to populate the picker.
use crate::{SheprdWindow, teleport::Host};
use gpui::Context;
use sheprd_client::ConnectTarget;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy)]
pub(in crate::menu) struct Installed {
    pub(in crate::menu) core: Option<bool>,
    pub(in crate::menu) sheprd: bool,
    pub(in crate::menu) t3: bool,
    pub(in crate::menu) tmux: bool,
}

impl Installed {
    fn read(host: &Host, cancelled: &AtomicBool) -> Option<Self> {
        if host.is_local() {
            return Some(Self {
                core: Some(crate::bundled::locate(sheprd_core_client::PROGRAM).is_some()),
                sheprd: crate::bundled::locate(crate::bundled::SHEPRD_ACP).is_some(),
                t3: sheprd_client::local_path::home_dir()
                    .is_some_and(|home| home.join(".sheprd-t3-token").is_file()),
                tmux: cfg!(feature = "tmux") && host.has_local("tmux"),
            });
        }
        // Use the bridge's and chat program's search paths, including the
        // remote app bundle. Strictly read-only: never starts a daemon.
        let script = remote_probe_script();
        let output = host
            .capture_within(&script, std::time::Duration::from_secs(5), cancelled)
            .ok()?;
        Some(parse_remote_probe(&output))
    }
}

pub(in crate::menu) fn remote_probe_script() -> String {
    format!(
        r#"set +u
{}
{}
if [ -n "$herdr_core" ]; then echo core; fi
if [ -n "$sheprd_acp" ]; then echo sheprd; fi
if [ -f "$HOME/.sheprd-t3-token" ]; then echo t3; fi
if command -v tmux >/dev/null 2>&1; then echo tmux; fi
"#,
        sheprd_client::core_bridge::locate_script(),
        crate::chat::remote_sheprd_acp_locate_script(),
    )
}

pub(in crate::menu) fn parse_remote_probe(output: &[u8]) -> Installed {
    let lines = String::from_utf8_lossy(output);
    let has = |name: &str| lines.lines().any(|line| line == name);
    Installed {
        core: Some(has("core")),
        sheprd: has("sheprd"),
        t3: has("t3"),
        tmux: has("tmux"),
    }
}

pub(in crate::menu) struct Probe {
    target: ConnectTarget,
    cancelled: Arc<AtomicBool>,
    found: Option<Installed>,
}

#[cfg(test)]
impl Probe {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(in crate::menu) fn fixture(target: ConnectTarget, core: bool) -> Self {
        Self::fixture_with_sheprd(target, core, false)
    }

    pub(in crate::menu) fn fixture_with_sheprd(
        target: ConnectTarget,
        core: bool,
        sheprd: bool,
    ) -> Self {
        Self {
            target,
            cancelled: Arc::default(),
            found: Some(Installed {
                core: Some(core),
                sheprd,
                t3: false,
                tmux: false,
            }),
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl SheprdWindow {
    fn worktree_probe_target(&self) -> Option<&ConnectTarget> {
        let index = self.worktree_host_index()?;
        Some(&self.endpoints.get(index)?.connection.target)
    }

    pub(super) fn checking_worktree_backends(&self) -> bool {
        self.menu
            .worktree_source()
            .and_then(|form| form.backend_probe.as_ref())
            .is_some_and(|probe| {
                self.worktree_probe_target()
                    .is_some_and(|target| target != &probe.target || probe.found.is_none())
            })
    }

    pub(super) fn installed_worktree_backends(&self) -> Option<Installed> {
        let probe = self.menu.worktree_source()?.backend_probe.as_ref()?;
        (self.worktree_probe_target()? == &probe.target)
            .then_some(probe.found)
            .flatten()
    }

    pub(in crate::menu) fn probe_worktree_backends(&mut self, cx: &mut Context<Self>) {
        // Test hosts have synthetic capabilities and must never dial a real host.
        if cfg!(test) || self.menu.worktree.is_none() {
            return;
        }
        let Some(target) = self.worktree_probe_target() else {
            return;
        };
        if self
            .menu
            .worktree
            .as_ref()
            .and_then(|form| form.backend_probe.as_ref())
            .is_some_and(|probe| &probe.target == target)
        {
            return;
        }
        let Ok(host) = Host::new(target) else {
            if let Some(form) = &mut self.menu.worktree {
                form.backend_probe = None;
            }
            return;
        };
        let target = target.clone();
        let Some(form) = &mut self.menu.worktree else {
            return;
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        form.backend_probe = Some(Probe {
            target,
            cancelled: cancelled.clone(),
            found: None,
        });
        let flag = cancelled.clone();
        let check = cx
            .background_executor()
            .spawn(async move { Installed::read(&host, &flag) });
        cx.spawn(async move |this, cx| {
            let found = check.await;
            let _ = this.update(cx, |this, cx| {
                this.with_worktree(|this| {
                    if let Some(probe) = this
                        .menu
                        .worktree
                        .as_mut()
                        .and_then(|form| form.backend_probe.as_mut())
                        && Arc::ptr_eq(&probe.cancelled, &cancelled)
                    {
                        // A failed check leaves Herdr to the connection state.
                        probe.found = Some(found.unwrap_or(Installed {
                            core: None,
                            sheprd: false,
                            t3: false,
                            tmux: false,
                        }));
                        cx.notify();
                    }
                })
            });
        })
        .detach();
    }
}
