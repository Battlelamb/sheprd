//! What reaches the person outside the app's windows: a notification when an
//! agent needs them, and the system-wide shortcut that disconnects every one.

use super::{Running, shell::Page, windows};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use gpui::{App, Global, SystemNotification};
use sheprd_vm_menubar::{
    controller::{MenuController, Ticket},
    model::{BrokerSnapshot, MenuAction},
    overview,
};
use std::{collections::BTreeMap, rc::Rc, time::Duration};

const TICK: Duration = Duration::from_millis(300);
/// The keys that disconnect every agent, by their place on a US keyboard.
const KEYS: &str = "control+alt+super+.";
/// As macOS writes them.
pub(crate) const KEYS_LABEL: &str = "⌃⌥⌘.";
const DISCONNECTED: &str = "disconnected";
const NEEDS: &str = "needs/";

struct Alerts {
    manager: Option<GlobalHotKeyManager>,
    held: Option<HotKey>,
    /// Whether macOS refused the keys, as when another app has them.
    refused: bool,
    /// What each machine that needs the person asked for.
    needs: BTreeMap<String, String>,
    disconnecting: Option<Ticket>,
}

impl Global for Alerts {}

/// Watches the controller for as long as the app runs.
pub(crate) fn start(controller: Rc<MenuController>, cx: &mut App) {
    let (pressed, presses) = async_channel::bounded(1);
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Pressed {
            let _ = pressed.try_send(());
        }
    }));
    cx.set_global(Alerts {
        manager: None,
        held: None,
        refused: false,
        needs: BTreeMap::new(),
        disconnecting: None,
    });
    cx.on_system_notification_response(|response, cx| {
        let machine = response.tag.strip_prefix(NEEDS).map(str::to_owned);
        windows::open_main(machine.map(Page::Machine), cx);
    });
    cx.spawn(async move |cx| {
        while presses.recv().await.is_ok() {
            cx.update(disconnect);
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        loop {
            cx.update(|cx| tick(&controller, cx));
            cx.background_executor().timer(TICK).await;
        }
    })
    .detach();
}

/// Whether the shortcut is wanted but another app has it.
pub(crate) fn shortcut_refused(cx: &App) -> bool {
    cx.try_global::<Alerts>()
        .is_some_and(|alerts| alerts.refused)
}

fn disconnect(cx: &mut App) {
    let ticket = cx
        .global::<Running>()
        .controller
        .dispatch(MenuAction::EmergencyDisconnect);
    cx.global_mut::<Alerts>().disconnecting = Some(ticket);
    say(DISCONNECTED, "Disconnecting all agents…", "", cx);
}

fn say(tag: &str, title: &str, body: &str, cx: &App) {
    cx.show_system_notification(SystemNotification {
        tag: tag.to_owned().into(),
        title: title.to_owned().into(),
        body: body.to_owned().into(),
        actions: Vec::new(),
    });
}

fn tick(controller: &MenuController, cx: &mut App) {
    let snapshot = controller.snapshot();
    hold_keys(snapshot.prefs.shortcut, cx);

    let alerts = cx.global_mut::<Alerts>();
    if let Some(ticket) = alerts.disconnecting
        && controller.is_done(ticket)
    {
        alerts.disconnecting = None;
        let failed = controller
            .feedback()
            .filter(|said| said.ticket == ticket && said.failed);
        match failed {
            Some(said) => say(DISCONNECTED, "Agents are still connected", &said.text, cx),
            None => say(
                DISCONNECTED,
                "Every agent is disconnected",
                "Connect each one again when you’re ready.",
                cx,
            ),
        }
    }

    // A broker that restarts has not answered anyone's question.
    if !snapshot.connected {
        return;
    }
    let now = needs(&snapshot);
    let alerts = cx.global_mut::<Alerts>();
    if alerts.needs == now {
        return;
    }
    let before = std::mem::replace(&mut alerts.needs, now.clone());
    for machine in before.keys().filter(|name| !now.contains_key(*name)) {
        cx.dismiss_system_notification(&format!("{NEEDS}{machine}"))
            .detach();
    }
    // An open window already shows it.
    if !snapshot.prefs.notify || cx.active_window().is_some() {
        return;
    }
    for machine in overview::machines(&snapshot) {
        if let Some((title, body)) = alert(&machine, before.get(&machine.name)) {
            say(&format!("{NEEDS}{}", machine.name), &title, &body, cx);
        }
    }
}

/// What each machine that waits for the person asked for.
fn needs(snapshot: &BrokerSnapshot) -> BTreeMap<String, String> {
    overview::machines(snapshot)
        .into_iter()
        .filter_map(|machine| Some((machine.name, machine.need?)))
        .collect()
}

/// The notification for `machine`, unless it asked the same `before`.
fn alert(machine: &overview::MachineView, before: Option<&String>) -> Option<(String, String)> {
    let need = machine.need.as_ref()?;
    if before == Some(need) {
        return None;
    }
    let who = machine.who.as_ref()?;
    let place = who.place.as_ref().map(overview::Place::label);
    let machine = match place {
        Some(place) => format!("{} · {place}", machine.name),
        None => machine.name.clone(),
    };
    Some((
        format!("{} needs you", who.name),
        format!("{need}\n{machine}"),
    ))
}

/// Takes or gives back the shortcut, as the person chose.
fn hold_keys(wanted: bool, cx: &mut App) {
    let alerts = cx.global_mut::<Alerts>();
    // Once refused, tried again when the person switches it off and on.
    if wanted == (alerts.held.is_some() || alerts.refused) {
        return;
    }
    if !wanted {
        alerts.refused = false;
        if let (Some(manager), Some(held)) = (&alerts.manager, alerts.held.take())
            && let Err(error) = manager.unregister(held)
        {
            tracing::warn!(%error, "Cannot give back the shortcut");
        }
        return;
    }
    if alerts.manager.is_none() {
        alerts.manager = GlobalHotKeyManager::new()
            .inspect_err(|error| tracing::warn!(%error, "No system-wide shortcuts"))
            .ok();
    }
    alerts.held = alerts
        .manager
        .as_ref()
        .zip(KEYS.parse::<HotKey>().ok())
        .and_then(|(manager, keys)| {
            manager
                .register(keys)
                .inspect_err(|error| tracing::warn!(%error, "Cannot take the shortcut"))
                .ok()
                .map(|()| keys)
        });
    alerts.refused = alerts.held.is_none();
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sheprd_machine_broker_client::protocol::{
        GuestOs, LeaseRole, LeaseSummary, MachineInfo, MachineState, Owner, OwnerContext, OwnerKind,
    };
    use std::collections::BTreeSet;

    #[test]
    fn each_new_need_is_said_once_with_who_and_where() {
        let owner = Owner::new("codex", "Codex", OwnerKind::Agent)
            .unwrap()
            .with_context(OwnerContext::new("storefront", Some("apple-pay".into())).ok());
        let info = MachineInfo {
            name: "qa".into(),
            guest_os: GuestOs::Macos,
            state: MachineState::Running,
            saved: false,
            ready: true,
            disk_bytes: 0,
            driver: Some(LeaseSummary {
                owner,
                role: LeaseRole::Driver,
                disposable: false,
                source_image: None,
                expires_in_seconds: 60,
                paused_for_human: Some("Sign in".into()),
            }),
            watchers: 0,
            disposable: false,
            source_image: None,
            parked: None,
        };
        let machine = overview::MachineView::new(&info, &BTreeSet::new());
        assert_eq!(
            alert(&machine, None),
            Some((
                "Codex needs you".to_owned(),
                "Sign in\nqa · storefront / apple-pay".to_owned()
            ))
        );
        assert_eq!(alert(&machine, Some(&"Sign in".to_owned())), None);
        assert!(alert(&machine, Some(&"Approve 2FA".to_owned())).is_some());
    }

    #[test]
    fn the_shortcut_is_one_macos_can_register() {
        assert!(KEYS.parse::<HotKey>().is_ok());
    }
}
