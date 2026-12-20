use super::*;
use crate::endpoint::routes::{ProbeResult, RouteProbe, RouteSelection, RouteSource};
use sheprd_client::{ConnectTarget, RouteKind};
use std::time::Instant;

#[gpui::test]
fn host_menu_shows_active_route_and_lets_user_pin_or_return_to_auto(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        crate::bind_keys(cx);
        let mut view = fixture_window(window, cx);
        view.endpoints[0].connection.target = ConnectTarget::Local;
        view.endpoints[0].collapsed = true;
        let mut endpoint = crate::endpoint::Endpoint::new(
            HOST.into(),
            "m4-pro-1".into(),
            ConnectTarget::Ssh {
                target: "m4-pro-1.taile9ca9.ts.net".into(),
                session: "default".into(),
            },
            true,
        );
        endpoint.never_connect();
        let routes = endpoint.routes.as_mut().unwrap();
        routes.add_discovered(
            "penso@m4-pro-1.local".into(),
            RouteKind::Lan,
            RouteSource::LocalDiscovery,
        );
        routes.add_discovered(
            "penso@r-73d6e8be8c302847.sheprd.invalid".into(),
            RouteKind::Relay,
            RouteSource::Fleet,
        );
        routes.apply_probe(
            vec![
                ProbeResult {
                    target: "penso@m4-pro-1.local".into(),
                    probe: RouteProbe::Reachable { rtt_ms: 1 },
                    detail: None,
                },
                ProbeResult {
                    target: "m4-pro-1.taile9ca9.ts.net".into(),
                    probe: RouteProbe::Reachable { rtt_ms: 8 },
                    detail: None,
                },
                ProbeResult {
                    target: "penso@r-73d6e8be8c302847.sheprd.invalid".into(),
                    probe: RouteProbe::Reachable { rtt_ms: 45 },
                    detail: Some("fra1".into()),
                },
            ],
            Instant::now(),
        );
        view.endpoints.push(endpoint);
        view
    });
    cx.simulate_resize(size(px(800.), px(600.)));
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));

    // Right-click the host header to open its context menu.
    let remote = cx.debug_bounds(HOST_HEADER).unwrap();
    cx.simulate_mouse_down(remote.center(), MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(remote.center(), MouseButton::Right, Modifiers::default());
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));

    // The menu shows the Connection… row with its active transport badge.
    assert!(cx.debug_bounds("host-menu-route").is_some());

    // Open the Connection route picker.
    let route_index = SSH_ACTIONS
        .iter()
        .position(|(action, _)| *action == Action::Route)
        .unwrap();
    let row = cx.debug_bounds(menu_row(route_index)).unwrap();
    cx.simulate_mouse_down(row.center(), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(row.center(), MouseButton::Left, Modifiers::default());
    assert_eq!(
        view.read_with(cx, |view, _| view.menu.page),
        Some(Page::DeviceRoute)
    );
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("device-routes").is_some());
    assert!(cx.debug_bounds("device-route-auto").is_some());
    assert!(cx.debug_bounds("device-route-0").is_some());
    assert!(cx.debug_bounds("device-route-1").is_some());
    assert!(cx.debug_bounds("device-route-2").is_some());

    // Candidates are listed in the order Auto prefers them, whatever their
    // ping: 0 = LAN (1 ms), 1 = Relay (45 ms), 2 = Tailscale (8 ms).
    // Click Relay (index 1) to pin it.
    let relay_row = cx.debug_bounds("device-route-1").unwrap();
    cx.simulate_mouse_down(relay_row.center(), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(relay_row.center(), MouseButton::Left, Modifiers::default());
    view.read_with(cx, |view, _| {
        let ep = view.endpoints.iter().find(|e| e.id == HOST).unwrap();
        assert_eq!(
            ep.connection.target,
            ConnectTarget::Ssh {
                target: "penso@r-73d6e8be8c302847.sheprd.invalid".into(),
                session: "default".into(),
            }
        );
        assert_eq!(
            ep.routes.as_ref().unwrap().selection,
            RouteSelection::Pinned("penso@r-73d6e8be8c302847.sheprd.invalid".into())
        );
    });

    // Click Auto to switch straight to Local (LAN, 1 ms).
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
    let auto_row = cx.debug_bounds("device-route-auto").unwrap();
    cx.simulate_mouse_down(auto_row.center(), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(auto_row.center(), MouseButton::Left, Modifiers::default());
    view.read_with(cx, |view, _| {
        let ep = view.endpoints.iter().find(|e| e.id == HOST).unwrap();
        assert_eq!(
            ep.connection.target,
            ConnectTarget::Ssh {
                target: "penso@m4-pro-1.local".into(),
                session: "default".into(),
            }
        );
        assert_eq!(ep.routes.as_ref().unwrap().selection, RouteSelection::Auto);
    });
}
