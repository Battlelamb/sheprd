//! The firewalld approval flow: what a service change's plan leaves for the
//! person to confirm, the dialog that asks, and the apply the answer grants.
//! The plan itself runs with the service change on the background executor;
//! this is everything around the confirmation, so the system password dialog
//! never arrives unannounced.

use super::Supervisor;
use crate::{
    config::RemoteConfig,
    i18n::fl,
    remote::firewall_dialog::{FirewallDialog, FirewallDialogHandle},
};
use gpui::{App, AppContext};
use sheprd_remote_control::app::firewalld::{Change, Error, Plan};
use std::sync::Arc;

/// The change a service change's plan left for the person's approval, and
/// the settings it was planned for: the dialog takes the change's words,
/// the apply the settings.
#[derive(Clone)]
pub(crate) struct Pending {
    /// The settings the change was planned for.
    pub(crate) config: RemoteConfig,
    /// The change the dialog describes.
    pub(crate) change: Change,
}

/// Why the firewalld port is not open, for Settings to explain beside the
/// switch until the next service change.
#[derive(Clone, Debug)]
pub(crate) enum Notice {
    /// The change failed; the error says why.
    Failed(Arc<Error>),
    /// The person chose Not now, or closed the dialog before answering.
    Declined,
}

impl Supervisor {
    /// Records what a service change's plan left for firewalld: a needed
    /// change waits for the person's approval, a failure warns, and anything
    /// else clears both.
    ///
    /// A plan that would only close a rule waits from the change that turned
    /// remote control off, never from a start that found it off: the first
    /// plan of a start clears instead, so launching Sheprd does not raise the
    /// dialog over a rule an earlier session left standing.
    pub(super) fn record_firewall_plan(
        &mut self,
        config: &RemoteConfig,
        plan: Result<Plan, Error>,
    ) {
        let starting = !self.firewall_planned;
        self.firewall_planned = true;
        match plan {
            Ok(Plan::Approval(Change::Close { port })) if starting => {
                tracing::info!(
                    port,
                    "A firewalld rule stands while remote control is off, at a start: not asking"
                );
                self.firewall_pending = None;
                self.firewall_notice = None;
            }
            Ok(Plan::Approval(change)) => {
                tracing::info!(?change, "firewalld needs a change for remote control");
                self.firewall_pending = Some(Pending {
                    config: config.clone(),
                    change,
                });
                self.firewall_notice = None;
            }
            Ok(other) => {
                tracing::debug!(?other, "firewalld needs no change for remote control");
                self.firewall_pending = None;
                self.firewall_notice = None;
            }
            Err(error) => {
                tracing::warn!(%error, "Cannot plan firewalld for remote control");
                self.firewall_pending = None;
                self.firewall_notice = Some(Notice::Failed(Arc::new(error)));
            }
        }
    }

    /// Brings the approval dialog in line with what waits. A change waits,
    /// and no apply is running and the app is not quitting, so its dialog is
    /// open; a plan that arrived while one applied waits for it to finish,
    /// and the apply's completion settles the dialog then.
    ///
    /// With nothing waiting, an open dialog is closed rather than left
    /// showing a change that is no longer coming: its Allow would take
    /// nothing and carry nothing out, leaving the person with a window that
    /// closed and no word on why. Closing raises no Not now notice, since
    /// there is nothing left to decline.
    pub(super) fn settle_firewall_dialog(cx: &mut App) {
        let waiting = cx.try_global::<Self>().is_some_and(|supervisor| {
            supervisor.firewall_pending.is_some()
                && !supervisor.firewall_applying
                && !supervisor.quitting
        });
        if waiting {
            Self::open_firewall_dialog(cx);
            return;
        }
        if let Some(handle) = cx.default_global::<FirewallDialogHandle>().0 {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    fn open_firewall_dialog(cx: &mut App) {
        if cx.global::<Self>().firewall_pending.is_none() {
            return;
        }
        let bounds = gpui::Bounds::centered(None, gpui::size(gpui::px(480.), gpui::px(240.)), cx);
        // The open runs in a task of its own, and the plan may move while
        // it does: the open waits behind any window still opening, so a
        // change that asks for the dialog again meanwhile waits for this
        // window instead of asking for a second one beside it, and both
        // the open and what it saves read the plan that waits when the
        // window is there — a plan cleared or replaced during the open is
        // honoured then, not after the fact.
        crate::opening::settled(
            move |cx| {
                let Some(Pending { change, .. }) = cx
                    .try_global::<Self>()
                    .and_then(|supervisor| supervisor.firewall_pending.clone())
                else {
                    return;
                };
                // One dialog for the app: an open one takes the newer change
                // and comes to the front, as the pairing window does.
                if let Some(handle) = cx.default_global::<FirewallDialogHandle>().0
                    && handle
                        .update(cx, |dialog, _, _| dialog.set_change(change))
                        .is_ok()
                {
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                    return;
                }
                crate::opening::window(
                    crate::aux_window::options(
                        bounds,
                        gpui::size(gpui::px(400.), gpui::px(200.)),
                        &fl!("remote-firewall-title"),
                    ),
                    move |window, cx| {
                        crate::taskbar::mark(window, cx);
                        cx.new(|cx| FirewallDialog::new(change, window, cx))
                    },
                    |opened, cx| match opened {
                        Ok(handle) => {
                            // The plan may have moved while the window was
                            // opening: what waits now is read before the dialog
                            // is registered, and the window showing a change
                            // that is no longer coming is closed rather than
                            // left for the person to answer.
                            let Some(Pending { change, .. }) = cx
                                .try_global::<Self>()
                                .and_then(|supervisor| supervisor.firewall_pending.clone())
                            else {
                                let _ = handle.update(cx, |_, window, _| window.remove_window());
                                return;
                            };
                            let window_id = handle.window_id();
                            cx.set_global(FirewallDialogHandle(Some(handle)));
                            // The plan moved under the opening window: the
                            // dialog takes the change that waits now.
                            let _ = handle.update(cx, |dialog, _, _| dialog.set_change(change));
                            // Closing the window without answering is a No: the
                            // port stays closed, and Settings says so.
                            cx.on_window_closed(move |cx, closed| {
                                if closed == window_id {
                                    Supervisor::decline_firewall(cx);
                                }
                            })
                            .detach();
                        }
                        Err(_) => tracing::error!("Unable to open the firewalld approval window"),
                    },
                    cx,
                );
            },
            cx,
        );
    }

    /// The person approved the waiting change: carry it out on the
    /// background executor, and warn if it fails.
    pub(crate) fn approve_firewall(cx: &mut App) {
        let (apply, pending) = {
            let supervisor = cx.global_mut::<Self>();
            let Some(pending) = supervisor.firewall_pending.take() else {
                return;
            };
            supervisor.firewall_applying = true;
            (supervisor.apply_firewall, pending)
        };
        let Pending { config, change } = pending;
        // The settings the approval was given, to tell apart an apply that
        // finished against the settings still standing from one that did not.
        let planned = config.clone();
        let task = cx
            .background_executor()
            .spawn(async move { apply(&config, &change) });
        let waiting = cx.spawn(async move |cx| {
            let result = task.await;
            cx.update(|cx| Self::firewall_apply_finished(result, &planned, cx));
        });
        cx.global_mut::<Self>().firewall_task = Some(waiting);
        cx.refresh_windows();
    }

    /// The approved change finished: record how it went, and give any plan
    /// that arrived while it ran its dialog, not the next service change.
    pub(super) fn firewall_apply_finished(
        result: Result<(), Error>,
        planned: &RemoteConfig,
        cx: &mut App,
    ) {
        let supervisor = cx.global_mut::<Self>();
        supervisor.firewall_applying = false;
        supervisor.firewall_task = None;
        // The settings can move while a change waits at the system dialog.
        // When they did, the record now describes what ran rather than what
        // the settings ask for, and the plan that made is stale: plan again
        // against what they say now. An open approved while remote control
        // turned off would otherwise leave the port open with the off
        // settings already reconciled, so no later tick would plan the close
        // that puts them back in line.
        let settings_moved = supervisor.config != *planned;
        if settings_moved {
            supervisor.synced = None;
        }
        match result {
            Ok(()) => {
                // What ran, and whether the port is open now, is the apply's
                // own to say: a re-plan can find nothing to do.
                tracing::info!("The firewalld change finished");
                supervisor.firewall_notice = None;
            }
            Err(error) => {
                tracing::warn!(%error, "Cannot change firewalld for remote control");
                supervisor.firewall_notice = Some(Notice::Failed(Arc::new(error)));
            }
        }
        Self::settle_firewall_dialog(cx);
        if settings_moved {
            Self::tick(cx);
        }
        cx.refresh_windows();
    }

    /// The person chose Not now, or closed the dialog: no change runs, and
    /// Settings says so until the next service change.
    pub(crate) fn decline_firewall(cx: &mut App) {
        let declined = cx.global_mut::<Self>().firewall_pending.take().is_some();
        if declined {
            cx.global_mut::<Self>().firewall_notice = Some(Notice::Declined);
            cx.refresh_windows();
        }
    }

    /// Why the firewalld port is not open, for Settings to explain beside
    /// the switch while the person is there to approve the change or open
    /// the port themselves.
    pub(crate) fn firewall_notice(cx: &App) -> Option<Notice> {
        cx.try_global::<Self>()?.firewall_notice.clone()
    }

    /// Whether an approved firewalld change is running now, for Settings
    /// to say so while the rule carries out.
    pub(crate) fn firewall_applying(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|supervisor| supervisor.firewall_applying)
    }
}
