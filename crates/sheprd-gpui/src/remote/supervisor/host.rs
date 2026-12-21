//! The real platform functions the supervisor injects: bringing this user's
//! service in line with the settings, restarting it, checking how long the
//! macOS application firewall approves the daemon, and planning and
//! applying the firewalld change for the remote control port. Each blocks;
//! the supervisor runs them on the background executor.

use super::{CheckApproval, Outcome, PlanFirewall, Send, service};
use crate::{config::RemoteConfig, remote};
use sheprd_remote_control::app::firewall::{self, Approval};
use sheprd_remote_control::app::firewalld::{self, Change, Plan};
use sheprd_remote_control::control;

/// The real service change: this user's host, the daemon's address.
pub(super) fn reconcile_host(config: &RemoteConfig, send: Send) -> crate::Result<Outcome> {
    let state_dir = remote::state_dir()?;
    let address = control::address(&state_dir);
    let host = remote::host(state_dir)?;
    service::reconcile(
        config,
        &host,
        |request| send(&address, request),
        service::run,
    )
    .map_err(Into::into)
}

/// The real approval check: the daemon the service runs, which is the one
/// beside the app after a service change.
pub(super) fn check_approval_host() -> Approval {
    let Some(program) = crate::bundled::locate(service::PROGRAM) else {
        return Approval::Lasting;
    };
    firewall::approval(&program).unwrap_or_else(|error| {
        tracing::debug!(%error, "Cannot tell how long the firewall allows remote control");
        Approval::Lasting
    })
}

/// The real restart: this user's host, and the daemon answering its address.
pub(super) fn restart_host(config: &RemoteConfig) -> crate::Result<Outcome> {
    let state_dir = remote::state_dir()?;
    let address = control::address(&state_dir);
    let host = remote::host(state_dir)?;
    service::restart(
        config,
        &host,
        |request| control::request(&address, request),
        service::run,
    )
    .map_err(Into::into)
}

/// The real plan: the record of the open port lives in this user's state
/// directory, beside the daemon's.
pub(super) fn plan_firewall_host(config: &RemoteConfig) -> Result<Plan, firewalld::Error> {
    let Ok(state_dir) = remote::state_dir() else {
        // Without a state directory no service runs either, and the
        // reconcile before this one has already said so.
        return Ok(Plan::NotApplicable);
    };
    firewalld::plan(&state_dir, config)
}

/// The real apply: the same state directory holds the record.
pub(super) fn apply_firewall_host(
    config: &RemoteConfig,
    approved: &Change,
) -> Result<(), firewalld::Error> {
    let Ok(state_dir) = remote::state_dir() else {
        return Ok(());
    };
    firewalld::apply(&state_dir, config, approved)
}

/// The firewall check after a service change: only a running service has
/// a daemon to approve.
pub(super) fn approval_after(
    config: &RemoteConfig,
    result: &crate::Result<Outcome>,
    check: CheckApproval,
) -> Approval {
    if config.enabled && result.is_ok() {
        check()
    } else {
        Approval::Lasting
    }
}

/// The firewalld plan after a service change: only a service that took the
/// settings plans a change, and a failed change plans nothing, for the
/// service, not the firewall, is what failed.
pub(super) fn plan_after(
    config: &RemoteConfig,
    result: &crate::Result<Outcome>,
    plan: PlanFirewall,
) -> Result<Plan, firewalld::Error> {
    if result.is_ok() {
        plan(config)
    } else {
        Ok(Plan::NotApplicable)
    }
}
