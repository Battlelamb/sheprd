//! Starting an agent in an existing space or directory, rather than in a new
//! worktree: a new tab of a Herdr 1 workspace, or a new terminal in a Herdr 2
//! or tmux checkout.

use super::*;

/// Opens a tab in an existing space (Herdr 1 workspace) or starts an agent
/// directly in an existing checkout directory (`cwd`, including Herdr 2 spaces).
#[allow(clippy::too_many_arguments)]
pub(super) fn launch_in_space(
    context: &StepContext<'_>,
    space: Option<&str>,
    cwd: Option<&str>,
    harness: &str,
    agent_args: &[String],
    mode: AgentMode,
    agent_position: u32,
    until: Until<'_>,
) -> Result<Launched, Error> {
    let acp = match mode {
        AgentMode::Chat => {
            Some(chat::find_program().ok_or(Error::Chat(chat::Error::ProgramMissing))?)
        }
        AgentMode::Terminal => None,
    };
    let label = format!("{}-{}", context.script_name, context.run);
    match context.drive {
        Drive::Herdr(herdr) => {
            herdr.ensure_server()?;
            let open = herdr.list_workspaces().unwrap_or_default();
            let resolved_space = space
                .map(str::to_owned)
                .or_else(|| {
                    let target = cwd?;
                    let target_canon =
                        std::fs::canonicalize(target).unwrap_or_else(|_| PathBuf::from(target));
                    open.iter()
                        .find(|ws| {
                            ws.path.as_deref().is_some_and(|p| {
                                std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p))
                                    == target_canon
                            })
                        })
                        .map(|ws| ws.id.clone())
                })
                .ok_or(Error::SpacesNeedHerdr)?;
            let pane = herdr.create_tab(&resolved_space, &label)?;
            let chat_endpoint = match acp {
                None => {
                    herdr.start_agent(&label, harness, &pane)?;
                    None
                }
                Some(acp) => {
                    let endpoint = EndpointId::random();
                    herdr.start_chat_in_pane(&pane, &acp, harness, agent_args, &endpoint)?;
                    Some(endpoint)
                }
            };
            let resolved_cwd = cwd
                .map(str::to_owned)
                .or_else(|| {
                    open.into_iter()
                        .find(|workspace| workspace.id == resolved_space)
                        .and_then(|workspace| workspace.path)
                })
                .unwrap_or_default();
            record_tracked_agent(context, agent_position, harness, &pane, &resolved_cwd)?;
            Ok(Launched {
                pane,
                cwd: resolved_cwd,
                chat_endpoint,
            })
        }
        Drive::HerdrCore(core) => {
            let dir = cwd
                .map(PathBuf::from)
                .or_else(|| space.map(PathBuf::from).filter(|p| p.is_dir()))
                .ok_or(Error::SpacesNeedHerdr)?;
            let dir_name = dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            let (started, chat_endpoint) = match acp {
                None => (
                    core.start_agent_in_dir(&dir, harness, &label, space, until)?,
                    None,
                ),
                Some(acp) => {
                    let endpoint = EndpointId::random();
                    let started = core.start_chat_in_dir(
                        &dir,
                        harness,
                        agent_args,
                        &label,
                        space,
                        dir_name.as_deref(),
                        &acp,
                        &endpoint,
                        until,
                    )?;
                    (started, Some(endpoint))
                }
            };
            let cwd_text = started.checkout.to_string_lossy().into_owned();
            record_tracked_agent(
                context,
                agent_position,
                harness,
                &started.terminal,
                &cwd_text,
            )?;
            Ok(Launched {
                pane: started.terminal,
                cwd: cwd_text,
                chat_endpoint,
            })
        }
        Drive::Tmux(tmux) => {
            let acp = acp.ok_or(crate::tmux::Error::TerminalAgent)?;
            let dir = cwd
                .map(PathBuf::from)
                .or_else(|| space.map(PathBuf::from).filter(|p| p.is_dir()))
                .ok_or(Error::SpacesNeedHerdr)?;
            let endpoint = EndpointId::random();
            let pane =
                tmux.start_chat_in_dir(&dir, harness, agent_args, &label, space, &acp, &endpoint)?;
            let cwd_text = dir.to_string_lossy().into_owned();
            record_tracked_agent(context, agent_position, harness, &pane, &cwd_text)?;
            Ok(Launched {
                pane,
                cwd: cwd_text,
                chat_endpoint: Some(endpoint),
            })
        }
        Drive::Sheprd(sheprd) => {
            let acp = acp.ok_or(crate::sheprd::Error::TerminalAgent)?;
            let dir = cwd
                .map(PathBuf::from)
                .or_else(|| space.map(PathBuf::from).filter(|p| p.is_dir()))
                .ok_or(Error::SpacesNeedHerdr)?;
            let endpoint = EndpointId::random();
            let pane = sheprd
                .start_chat_in_dir(&dir, harness, agent_args, &label, space, &acp, &endpoint)?;
            let cwd_text = dir.to_string_lossy().into_owned();
            record_tracked_agent(context, agent_position, harness, &pane, &cwd_text)?;
            Ok(Launched {
                pane,
                cwd: cwd_text,
                chat_endpoint: Some(endpoint),
            })
        }
    }
}
