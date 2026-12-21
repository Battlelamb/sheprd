//! The approval flow around a service change's plan: a needed change waits
//! for the dialog, the answer runs or skips the apply, and a failure or a
//! No warns in Settings until the next service change clears it.

use super::*;
use crate::log_window::Appearance;
// This module's own name shadows the glob-imported `firewalld`.
use sheprd_remote_control::app::firewalld;
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

/// The tests below share the stubs' record below, so they run one at a
/// time, as a machine's settings writes are serialized.
static TEST_LOCK: Mutex<()> = Mutex::new(());

/// The plan the stub answers with, and the counts of what ran.
static ANSWER: Mutex<Option<Plan>> = Mutex::new(None);
static PLANS: AtomicUsize = AtomicUsize::new(0);
static APPLIES: AtomicUsize = AtomicUsize::new(0);
/// Applies that fail while this stands, each taking one away.
static APPLY_FAILS: AtomicUsize = AtomicUsize::new(0);
/// Plans that fail while this stands.
static PLAN_FAILS: AtomicUsize = AtomicUsize::new(0);

fn reset() {
    PLANS.store(0, Ordering::SeqCst);
    APPLIES.store(0, Ordering::SeqCst);
    APPLY_FAILS.store(0, Ordering::SeqCst);
    PLAN_FAILS.store(0, Ordering::SeqCst);
    *ANSWER.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

fn answer(plan: Plan) {
    *ANSWER.lock().unwrap_or_else(PoisonError::into_inner) = Some(plan);
}

fn plan_stub(_config: &RemoteConfig) -> Result<Plan, firewalld::Error> {
    PLANS.fetch_add(1, Ordering::SeqCst);
    if PLAN_FAILS.load(Ordering::SeqCst) > 0 {
        PLAN_FAILS.fetch_sub(1, Ordering::SeqCst);
        return Err(firewalld::Error::Failed {
            program: "firewall-cmd",
            message: "RUNNING".to_owned(),
        });
    }
    let answer = *ANSWER.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(answer.unwrap_or(Plan::Unchanged))
}

fn apply_stub(_config: &RemoteConfig, _approved: &Change) -> Result<(), firewalld::Error> {
    APPLIES.fetch_add(1, Ordering::SeqCst);
    if APPLY_FAILS.load(Ordering::SeqCst) > 0 {
        APPLY_FAILS.fetch_sub(1, Ordering::SeqCst);
        return Err(firewalld::Error::Failed {
            program: "firewall-cmd",
            message: "RUNNING".to_owned(),
        });
    }
    Ok(())
}

/// The open approval dialog's window, if one stands open. The handle global
/// keeps the last window opened however it ended, so a closed one is told
/// apart by no longer being among the app's windows.
fn dialog_open(cx: &mut TestAppContext) -> Option<gpui::WindowId> {
    cx.update(|cx| {
        let handle = cx
            .default_global::<crate::remote::firewall_dialog::FirewallDialogHandle>()
            .0;
        let id = handle.as_ref().map(|handle| handle.window_id())?;
        cx.windows()
            .iter()
            .any(|window| window.window_id() == id)
            .then_some(id)
    })
}

fn panic_stub(_config: &RemoteConfig) -> Result<Plan, firewalld::Error> {
    panic!("firewalld plan ran when it should not have");
}

fn moved() -> RemoteConfig {
    RemoteConfig { port: 9000, ..on() }
}

/// A supervisor whose firewalld plan and apply are the stubs above. The
/// approval dialog renders with the app's appearance, so the tests that
/// open it set one up.
fn install(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Appearance::default());
        Supervisor::fixture(cx, on(), silent_daemon);
        cx.global_mut::<Supervisor>().plan_firewall = plan_stub;
        cx.global_mut::<Supervisor>().apply_firewall = apply_stub;
    });
}

fn pending(cx: &mut TestAppContext) -> Option<Pending> {
    cx.update(|cx| cx.global::<Supervisor>().firewall_pending.clone())
}

#[gpui::test]
fn a_service_change_needing_approval_waits_for_it(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 9000 }));
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    assert_eq!(PLANS.load(Ordering::SeqCst), 1);
    // Nothing is carried out before the person answers.
    assert_eq!(APPLIES.load(Ordering::SeqCst), 0);
    let waiting = pending(cx).unwrap();
    assert_eq!(waiting.config.port, 9000);
    assert_eq!(waiting.change, Change::Open { port: 9000 });
    cx.update(|cx| assert!(Supervisor::firewall_notice(cx).is_none()));
}

#[gpui::test]
fn a_plan_waiting_during_an_apply_gets_its_dialog_when_the_apply_finishes(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    // A plan parks while an apply runs, as a service change during an
    // apply would leave it: nothing opens for it yet.
    cx.update(|cx| {
        cx.global_mut::<Supervisor>().firewall_applying = true;
        cx.global_mut::<Supervisor>().firewall_pending = Some(Pending {
            config: on(),
            change: Change::Open { port: 9500 },
        });
        cx.global_mut::<Supervisor>().firewall_notice = None;
    });
    cx.update(Supervisor::settle_firewall_dialog);
    assert!(dialog_open(cx).is_none());
    // The apply finishes well: the waiting plan gets its dialog, and the
    // plan still waits for the person's answer.
    // The settings did not move while the apply ran, so nothing replans and
    // the plan that waits keeps its dialog.
    cx.update(|cx| Supervisor::firewall_apply_finished(Ok(()), &on(), cx));
    cx.run_until_parked();
    assert!(dialog_open(cx).is_some());
    let waiting = pending(cx).unwrap();
    assert_eq!(waiting.change, Change::Open { port: 9500 });
    cx.update(|cx| assert!(!Supervisor::busy(cx)));
}

#[gpui::test]
fn a_dialog_is_closed_when_a_later_plan_needs_nothing(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 9000 }));
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    assert!(dialog_open(cx).is_some());
    // The settings move back while the dialog stands open, so the next plan
    // needs nothing. The dialog closes rather than staying open with a
    // change that is no longer coming, whose Allow would carry nothing out.
    answer(Plan::Unchanged);
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, on()));
    cx.run_until_parked();
    assert!(dialog_open(cx).is_none());
    assert!(pending(cx).is_none());
    // Nothing was declined and nothing ran, so Settings says nothing: the
    // change simply stopped being needed.
    cx.update(|cx| assert!(Supervisor::firewall_notice(cx).is_none()));
    assert_eq!(APPLIES.load(Ordering::SeqCst), 0);
}

/// The plan moves while the dialog's window is still opening: what waits
/// is read when the window is there, not what waited when the open was
/// asked for. A plan cleared during the open leaves no dialog standing
/// over a change that is no longer coming, whose Allow would take nothing
/// and carry nothing out.
#[gpui::test]
fn a_plan_cleared_while_the_dialog_opens_leaves_no_dialog(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    // A change waits, and the dialog's open is asked for: the window opens
    // in a task of its own, not yet.
    cx.update(|cx| {
        cx.global_mut::<Supervisor>().firewall_pending = Some(Pending {
            config: on(),
            change: Change::Open { port: 9500 },
        });
        Supervisor::settle_firewall_dialog(cx);
    });
    // While it opens, the settings move so the next plan needs nothing: the
    // plan is cleared, and settling finds no dialog open yet to close.
    cx.update(|cx| {
        cx.global_mut::<Supervisor>().firewall_pending = None;
        Supervisor::settle_firewall_dialog(cx);
    });
    cx.run_until_parked();
    // The window that was opening reads what waits now — nothing — and is
    // closed rather than left standing over a change no one asks for.
    assert!(dialog_open(cx).is_none());
    assert!(pending(cx).is_none());
}

/// The plan moves while the dialog's window is still opening, and the
/// window asks about the change that waits when it is there — not a second
/// dialog beside the first: one dialog for the app, taking the newer
/// change, so Allow carries out the change the person was shown.
#[gpui::test]
fn a_plan_replaced_while_the_dialog_opens_asks_about_the_new_change(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    let before = cx.update(|cx| cx.windows().len());
    // A change waits, and the dialog's open is asked for: the window opens
    // in a task of its own, not yet.
    cx.update(|cx| {
        cx.global_mut::<Supervisor>().firewall_pending = Some(Pending {
            config: on(),
            change: Change::Open { port: 9500 },
        });
        Supervisor::settle_firewall_dialog(cx);
    });
    // While it opens, the settings move: another change waits now. The
    // dialog's open waits behind the window still opening instead of asking
    // for a second one beside it.
    cx.update(|cx| {
        cx.global_mut::<Supervisor>().firewall_pending = Some(Pending {
            config: moved(),
            change: Change::Open { port: 9000 },
        });
        Supervisor::settle_firewall_dialog(cx);
    });
    cx.run_until_parked();
    // One dialog opened, not one per plan that arrived while it opened.
    assert_eq!(
        cx.update(|cx| cx.windows().len()) - before,
        1,
        "one dialog, not one per plan"
    );
    assert!(dialog_open(cx).is_some());
    // The dialog asks about the change that waits now, not the one the
    // settings have moved on from.
    let shown = cx.update(|cx| {
        cx.default_global::<crate::remote::firewall_dialog::FirewallDialogHandle>()
            .0
            .map(|handle| handle.root(cx).unwrap().read(cx).change())
    });
    assert_eq!(shown, Some(Change::Open { port: 9000 }));
    assert_eq!(pending(cx).unwrap().change, Change::Open { port: 9000 });
}

#[gpui::test]
fn approving_runs_the_apply_and_clears_everything(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 9000 }));
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    cx.update(Supervisor::approve_firewall);
    cx.run_until_parked();
    assert_eq!(APPLIES.load(Ordering::SeqCst), 1);
    assert!(pending(cx).is_none());
    cx.update(|cx| {
        assert!(Supervisor::firewall_notice(cx).is_none());
        assert!(!Supervisor::busy(cx));
    });
}

#[gpui::test]
fn a_failed_apply_warns_until_the_next_change(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 9000 }));
    APPLY_FAILS.store(1, Ordering::SeqCst);
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    cx.update(Supervisor::approve_firewall);
    cx.run_until_parked();
    assert!(pending(cx).is_none());
    cx.update(|cx| {
        // The service took the settings; only the firewall warns.
        assert!(Supervisor::failure(cx).is_none());
        assert!(matches!(
            Supervisor::firewall_notice(cx),
            Some(Notice::Failed(_))
        ));
    });
}

#[gpui::test]
fn declining_warns_and_runs_nothing(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 9000 }));
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    cx.update(Supervisor::decline_firewall);
    cx.run_until_parked();
    assert_eq!(APPLIES.load(Ordering::SeqCst), 0);
    assert!(pending(cx).is_none());
    cx.update(|cx| {
        assert!(matches!(
            Supervisor::firewall_notice(cx),
            Some(Notice::Declined)
        ));
    });
}

/// Settings that moved while an approved change waited at the system dialog:
/// the apply finishes against settings that are no longer current, so the
/// supervisor plans again rather than keep the plan made before it ran. The
/// off settings were already reconciled when the change was approved, so
/// nothing else would ever plan the close that puts them back in line.
#[gpui::test]
fn settings_that_moved_during_an_apply_are_planned_again(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    let planned = on();
    cx.update(|cx| {
        cx.global_mut::<Supervisor>().firewall_applying = true;
        cx.global_mut::<Supervisor>().firewall_pending = Some(Pending {
            config: planned.clone(),
            change: Change::Open { port: 9500 },
        });
    });
    // Remote control turns off, and reconciles, while the change waits.
    cx.update(|cx| {
        Supervisor::apply_config_for_tests(
            cx,
            RemoteConfig {
                enabled: false,
                ..planned.clone()
            },
        )
    });
    cx.run_until_parked();
    let before = PLANS.load(Ordering::SeqCst);
    // The apply finishes against the settings it was approved for.
    cx.update(|cx| Supervisor::firewall_apply_finished(Ok(()), &planned, cx));
    cx.run_until_parked();
    assert!(
        PLANS.load(Ordering::SeqCst) > before,
        "the plan ran again against the settings that moved"
    );
}

/// The dialog takes the keyboard as it opens. A background event opens it,
/// and no other window holds the keyboard for one, so without taking focus
/// itself Escape would reach nothing until the person reached for the
/// pointer first.
#[gpui::test]
fn the_dialog_takes_the_keyboard_as_it_opens(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 9000 }));
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    let opened = cx.update(|cx| {
        cx.default_global::<crate::remote::firewall_dialog::FirewallDialogHandle>()
            .0
    });
    let Some(opened) = opened else {
        panic!("the approval dialog is open");
    };
    assert!(dialog_open(cx).is_some(), "the approval dialog is open");
    // Escape is Not now, on a keyboard the dialog took for itself.
    cx.simulate_keystrokes(gpui::AnyWindowHandle::from(opened), "escape");
    cx.run_until_parked();
    assert_eq!(APPLIES.load(Ordering::SeqCst), 0);
    assert!(pending(cx).is_none());
    assert!(dialog_open(cx).is_none(), "Escape closed the dialog");
    cx.update(|cx| {
        assert!(matches!(
            Supervisor::firewall_notice(cx),
            Some(Notice::Declined)
        ));
    });
}

#[gpui::test]
fn a_failed_service_change_plans_nothing(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    cx.update(|cx| {
        Supervisor::fixture(cx, on(), silent_daemon);
        cx.global_mut::<Supervisor>().plan_firewall = panic_stub;
        cx.global_mut::<Supervisor>().reconcile =
            |_, _| Err(crate::remote::Error::ProgramMissing.into());
    });
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    assert_eq!(PLANS.load(Ordering::SeqCst), 0);
    cx.update(|cx| {
        assert!(Supervisor::failure(cx).is_some());
        assert!(Supervisor::firewall_notice(cx).is_none());
    });
}

#[gpui::test]
fn a_plan_failure_warns_without_a_dialog(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    PLAN_FAILS.store(1, Ordering::SeqCst);
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    assert_eq!(PLANS.load(Ordering::SeqCst), 1);
    assert!(pending(cx).is_none());
    cx.update(|cx| {
        assert!(Supervisor::failure(cx).is_none());
        assert!(matches!(
            Supervisor::firewall_notice(cx),
            Some(Notice::Failed(_))
        ));
    });
}

#[gpui::test]
fn a_restart_plans_too(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 7443 }));
    cx.update(|cx| assert!(Supervisor::restart(cx)));
    cx.run_until_parked();
    assert_eq!(PLANS.load(Ordering::SeqCst), 1);
    assert!(pending(cx).is_some());
}

#[gpui::test]
fn an_unchanged_plan_clears_an_old_notice(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 9000 }));
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    cx.update(Supervisor::decline_firewall);
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(matches!(
            Supervisor::firewall_notice(cx),
            Some(Notice::Declined)
        ));
    });
    // The next change plans nothing, and the notice goes with it.
    answer(Plan::Unchanged);
    let another = RemoteConfig { port: 9500, ..on() };
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, another));
    cx.run_until_parked();
    assert!(pending(cx).is_none());
    cx.update(|cx| assert!(Supervisor::firewall_notice(cx).is_none()));
}

#[gpui::test]
fn retry_closes_a_dialog_standing_over_the_old_plan(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    answer(Plan::Approval(Change::Open { port: 9000 }));
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, moved()));
    cx.run_until_parked();
    assert!(dialog_open(cx).is_some());
    // Retry plans again from scratch. Until that plan lands the open dialog
    // has nothing to approve, so it goes at once instead of standing with an
    // Allow that would take nothing and carry nothing out.
    cx.update(Supervisor::retry);
    assert!(dialog_open(cx).is_none());
    assert!(pending(cx).is_none());
    // The plan Retry asked for then gets its own dialog.
    cx.run_until_parked();
    assert!(dialog_open(cx).is_some());
    assert_eq!(pending(cx).unwrap().change, Change::Open { port: 9000 });
}

#[gpui::test]
fn a_start_with_remote_control_off_does_not_ask_to_close(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    // A start: nothing has taken the settings yet, so the plan this reconcile
    // makes is the start's, and remote control is off in it.
    cx.update(|cx| {
        Supervisor::fixture(cx, RemoteConfig::default(), silent_daemon);
        cx.global_mut::<Supervisor>().synced = None;
        cx.global_mut::<Supervisor>().plan_firewall = plan_stub;
    });
    answer(Plan::Approval(Change::Close { port: 7443 }));
    cx.update(Supervisor::tick);
    cx.run_until_parked();
    assert_eq!(PLANS.load(Ordering::SeqCst), 1);
    // A rule an earlier session left standing is left for the next change:
    // the dialog belongs to turning remote control off, not to a start that
    // found it off. Nothing waits, no window opens, and Settings says nothing.
    assert!(pending(cx).is_none());
    assert!(dialog_open(cx).is_none());
    cx.update(|cx| assert!(Supervisor::firewall_notice(cx).is_none()));
    assert_eq!(APPLIES.load(Ordering::SeqCst), 0);
}

#[gpui::test]
fn turning_remote_control_off_asks_to_close(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    install(cx);
    // The start's own plan, which needs nothing.
    cx.update(|cx| cx.global_mut::<Supervisor>().synced = None);
    answer(Plan::Unchanged);
    cx.update(Supervisor::tick);
    cx.run_until_parked();
    assert_eq!(PLANS.load(Ordering::SeqCst), 1);
    // Then the person turns remote control off: this is the change the dialog
    // belongs to, so the rule left standing is offered for closing.
    answer(Plan::Approval(Change::Close { port: 7443 }));
    cx.update(|cx| Supervisor::apply_config_for_tests(cx, RemoteConfig::default()));
    cx.run_until_parked();
    assert_eq!(PLANS.load(Ordering::SeqCst), 2);
    assert!(pending(cx).is_some());
    assert!(dialog_open(cx).is_some());
    assert_eq!(APPLIES.load(Ordering::SeqCst), 0);
}

#[gpui::test]
fn a_disabled_config_never_plans(cx: &mut TestAppContext) {
    let _held = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    reset();
    cx.update(|cx| {
        Supervisor::fixture(cx, RemoteConfig::default(), silent_daemon);
        cx.global_mut::<Supervisor>().plan_firewall = panic_stub;
    });
    cx.run_until_parked();
    assert_eq!(PLANS.load(Ordering::SeqCst), 0);
}
