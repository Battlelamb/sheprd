use super::*;

#[test]
fn a_machine_tab_is_listed_by_its_kind_and_name() {
    let scope = Scope::local(Path::new("/tmp/herdr.sock"));
    let mut store = Store::default();
    let name = crate::machine::Name::try_from("work".to_owned()).unwrap();
    store.open(scope, "w_1", Some(Location::Machine { name }), None);
    let listed: Vec<TabInfo> = store.tabs().map(info).collect();
    assert_eq!(listed[0].kind, TabKind::Machine);
    assert_eq!(listed[0].location.as_deref(), Some("work"));
    assert!(!TabKind::Machine.is_page());
}

#[gpui::test]
fn agent_machine_tabs_open_once_without_navigating(cx: &mut gpui::TestAppContext) {
    let (view, cx) = window(cx);
    let caller = Caller {
        workspace_id: Some("w1".into()),
        ..Caller::default()
    };
    let name = crate::machine::Name::try_from("work".to_owned()).unwrap();
    for location in [
        Location::Machine { name: name.clone() },
        Location::RemoteMachine {
            endpoint: "host".into(),
            name,
        },
    ] {
        cx.cx.update(|cx| {
            let key = arrive::workspace(&caller, cx).unwrap();
            let first = arrive::background_tab(key.clone(), location.clone(), cx);
            assert!(matches!(&first, Response::Tab { reply: Reply::Opened { workspace, .. } } if workspace == "w1"));
            assert_eq!(first, arrive::background_tab(key, location, cx));
            let view = view.read(cx);
            assert!(view.shows_workspace(0, "w0"));
            assert!(view.pending_navigation.is_none());
        });
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[gpui::test]
fn machine_setup_opens_the_tab_and_starts_the_guide(cx: &mut gpui::TestAppContext) {
    let (_view, cx) = window(cx);
    let caller = Caller {
        workspace_id: Some("w1".into()),
        ..Caller::default()
    };
    let name = crate::machine::Name::try_from("arrive-setup-test".to_owned()).unwrap();
    cx.cx.update(|cx| {
        let key = arrive::workspace(&caller, cx).unwrap();
        let response = arrive::open_resolved_machine(key, name.clone(), true, cx);
        assert!(matches!(
            response,
            Response::Tab {
                reply: Reply::Opened { .. }
            }
        ));
        assert_eq!(
            crate::machine::guide::shown(&name).map(|shown| shown.step),
            Some(crate::machine::guide::Step::SignIn)
        );
        crate::machine::guide::forget(&name);
    });
}

/// A Mac makes Ubuntu from `machine new --os linux`, sends macOS to Settings,
/// refuses guests only Linux KVM runs, and lets `--from IMAGE` win over
/// `--os` as Linux does.
#[cfg(target_os = "macos")]
#[test]
fn a_mac_routes_each_guest_os() {
    use super::super::machines::{MacRoute, mac_route};
    use sheprd_control_protocol::protocol::tabs::GuestOs;
    assert_eq!(mac_route(GuestOs::Linux, false), MacRoute::Linux);
    assert_eq!(mac_route(GuestOs::Macos, false), MacRoute::Shared);
    assert_eq!(mac_route(GuestOs::Windows, false), MacRoute::Unsupported);
    assert_eq!(mac_route(GuestOs::Custom, false), MacRoute::Unsupported);
    for os in [GuestOs::Linux, GuestOs::Windows, GuestOs::Custom] {
        assert_eq!(mac_route(os, true), MacRoute::Shared);
    }
}
