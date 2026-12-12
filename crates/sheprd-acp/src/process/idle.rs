//! An idle agent can still own an unreported command. Only let a known
//! set of disposable tool servers accompany it into hibernation. If procfs
//! cannot account for the whole tree, keep the agent.

use std::{fs, io::Read, path::Path};

use super::{AgentProcess, Leader, exited};

impl AgentProcess {
    pub(crate) fn can_hibernate(&self) -> bool {
        let pid = self.id();
        only_helpers(pid, Path::new("/proc")).unwrap_or(false)
            && matches!(&*self.lock(), Leader::Owned(child) if exited(child) == Ok(false))
    }
}

fn only_helpers(pid: u32, root: &Path) -> Option<bool> {
    let mut pending = vec![pid];
    let mut budget = 256;
    while let Some(parent) = pending.pop() {
        for task in fs::read_dir(root.join(parent.to_string()).join("task")).ok()? {
            if budget == 0 {
                return None;
            }
            budget -= 1;
            let mut children = String::new();
            fs::File::open(task.ok()?.path().join("children"))
                .ok()?
                .take(4097)
                .read_to_string(&mut children)
                .ok()?;
            if children.len() > 4096 {
                return None;
            }
            for child in children.split_whitespace() {
                if pending.len() >= 32 {
                    return None;
                }
                let id = child.parse::<u32>().ok()?;
                let dir = root.join(id.to_string());
                let exe = fs::read_link(dir.join("exe")).ok()?;
                let mut args = Vec::new();
                fs::File::open(dir.join("cmdline"))
                    .ok()?
                    .take(4096)
                    .read_to_end(&mut args)
                    .ok()?;
                let arg = args.split(|b| *b == 0).nth(1)?;
                let helper = match exe.file_name()?.to_str()? {
                    "sheprd-acp" => matches!(
                        std::str::from_utf8(arg).ok()?,
                        crate::thread_mcp::COMMAND | crate::rail_mcp::COMMAND
                    ),
                    "node" => Path::new(std::str::from_utf8(arg).ok()?).ends_with("cua-repl.mjs"),
                    "node_repl" => arg.is_empty(),
                    "codex-code-mode-host" => arg == b"--listen",
                    _ => false,
                };
                if !helper {
                    return Some(false);
                }
                pending.push(id);
            }
        }
    }
    Some(true)
}

#[cfg(test)]
mod tests;
