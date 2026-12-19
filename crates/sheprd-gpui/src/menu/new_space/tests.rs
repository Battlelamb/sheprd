use super::*;
use crate::{
    chat::Program,
    config::DeviceFooter,
    sidebar::layout_tests::{fixture_window, full_draw},
};
use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};
use sheprd_client::ConnectTarget;

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
}

#[gpui::test]
fn new_space_modal_centers_in_canvas_without_covering_sidebar(cx: &mut TestAppContext) {
    let (_view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.features.acp_chats = true;
        view.endpoints[0].connection.target = ConnectTarget::Local;
        view.chats.program = Program::Found("/opt/sheprd-acp".into());
        view.chats.agents.record(
            &view.endpoints[0].id.clone(),
            vec![Agent::Claude, Agent::Codex],
        );
        view
    });
    cx.simulate_resize(size(px(800.), px(600.)));
    draw(cx);
    let sidebar = cx.debug_bounds("sidebar").unwrap();
    let top_plus = cx.debug_bounds("sidebar-new-space").unwrap();
    cx.simulate_click(top_plus.center(), Modifiers::none());
    draw(cx);
    let panel = cx.debug_bounds("menu-panel").unwrap();
    assert!(
        panel.left() >= sidebar.right(),
        "modal {panel:?} must not overlap expanded sidebar {sidebar:?}"
    );
}

#[gpui::test]
fn new_space_footer_stays_visible_in_short_window_with_many_hosts(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.features.acp_chats = true;
        view.endpoints[0].connection.target = ConnectTarget::Local;
        view.chats.program = Program::Found("/opt/sheprd-acp".into());
        view.chats
            .agents
            .record(&view.endpoints[0].id.clone(), Agent::ALL.to_vec());
        for i in 0..18 {
            view.endpoints.push(crate::endpoint::Endpoint::new(
                format!("ssh:host-{i}"),
                format!("host-{i:02}.example.internal"),
                ConnectTarget::Ssh {
                    target: format!("me@host-{i}"),
                    session: "default".into(),
                },
                true,
            ));
        }
        view
    });
    cx.simulate_resize(size(px(900.), px(700.)));
    draw(cx);
    cx.update(|window, cx| view.update(cx, |view, cx| view.open_new_space_modal(None, window, cx)));
    draw(cx);
    let expander = cx.debug_bounds("new-space-hosts-all").unwrap();
    cx.simulate_click(expander.center(), Modifiers::none());
    draw(cx);
    cx.simulate_resize(size(px(900.), px(340.)));
    draw(cx);

    let panel = cx.debug_bounds("menu-panel").unwrap();
    let body = cx.debug_bounds("new-space-body").unwrap();
    let launch = cx.debug_bounds("new-space-launch").unwrap();
    assert!(body.size.height > px(0.), "body collapsed: {body:?}");
    assert!(
        launch.bottom() <= panel.bottom(),
        "launch button {launch:?} clipped below {panel:?}"
    );
    assert!(
        body.bottom() <= launch.top(),
        "scrollable body {body:?} must end above footer {launch:?}"
    );
}

#[gpui::test]
fn arrow_keys_cycle_agents_while_empty_search_has_focus(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.features.acp_chats = true;
        view.endpoints[0].connection.target = ConnectTarget::Local;
        view.chats.program = Program::Found("/opt/sheprd-acp".into());
        view.chats.agents.record(
            &view.endpoints[0].id.clone(),
            vec![Agent::Claude, Agent::Codex],
        );
        view
    });
    cx.simulate_resize(size(px(1000.), px(700.)));
    draw(cx);
    cx.update(|window, cx| view.update(cx, |view, cx| view.open_new_space_modal(None, window, cx)));
    draw(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.menu.new_space.as_ref().unwrap().agent,
            Some(Agent::Claude)
        );
    });
    cx.simulate_keystrokes("right");
    draw(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.menu.new_space.as_ref().unwrap().agent,
            Some(Agent::Codex)
        );
    });
    cx.simulate_keystrokes("left");
    draw(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.menu.new_space.as_ref().unwrap().agent,
            Some(Agent::Claude)
        );
    });
}

#[gpui::test]
fn searching_for_a_host_probes_and_refreshes_its_agents(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.features.acp_chats = true;
        view.endpoints[0].connection.target = ConnectTarget::Local;
        view.chats.program = Program::Found("/opt/sheprd-acp".into());
        view.chats
            .agents
            .record(&view.endpoints[0].id.clone(), vec![Agent::Claude]);
        let remote = crate::endpoint::Endpoint::new(
            "ssh:studio".into(),
            "studio".into(),
            ConnectTarget::Ssh {
                target: "me@studio".into(),
                session: "default".into(),
            },
            true,
        );
        view.endpoints.push(remote);
        view.chats.agents.record("ssh:studio", vec![Agent::Codex]);
        view
    });
    cx.simulate_resize(size(px(1000.), px(700.)));
    draw(cx);
    cx.update(|window, cx| view.update(cx, |view, cx| view.open_new_space_modal(None, window, cx)));
    draw(cx);
    cx.simulate_input("studio");
    draw(cx);
    view.read_with(cx, |view, _| {
        let state = view.menu.new_space.as_ref().unwrap();
        assert_eq!(state.endpoint_id, "ssh:studio");
        assert_eq!(state.agent, Some(Agent::Codex));
    });
}

#[gpui::test]
fn hidden_device_footer_keeps_the_app_menu_button_accessible(cx: &mut TestAppContext) {
    for footer in [DeviceFooter::Never, DeviceFooter::Auto] {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = fixture_window(window, cx);
            view.config.sidebar_style.device_footer = footer;
            view
        });
        cx.simulate_resize(size(px(900.), px(600.)));
        draw(cx);
        assert!(cx.debug_bounds("device-footer").is_none());
        let menu = cx
            .debug_bounds("sidebar-menu")
            .unwrap_or_else(|| panic!("sidebar-menu missing when device_footer={footer:?}"));
        cx.simulate_click(menu.center(), Modifiers::none());
        draw(cx);
        view.read_with(cx, |view, _| assert_eq!(view.menu.page, Some(Page::Menu)));
    }
}
