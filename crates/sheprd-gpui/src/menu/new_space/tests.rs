use super::*;
use crate::{
    chat::Program,
    config::DeviceFooter,
    sidebar::layout_tests::{fixture_window, full_draw},
};
use gpui::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext, px, size};
use sheprd_client::ConnectTarget;

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    let Some(bounds) = cx.debug_bounds(selector) else {
        panic!("missing debug bounds for {selector}");
    };
    bounds
}

fn selected_agent(view: &SheprdWindow) -> Option<Agent> {
    let Some(state) = view.menu.new_space.as_ref() else {
        panic!("new_space modal is not open");
    };
    state.agent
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
    let sidebar = bounds(cx, "sidebar");
    let top_plus = bounds(cx, "sidebar-new-space");
    cx.simulate_click(top_plus.center(), Modifiers::none());
    draw(cx);
    let panel = bounds(cx, "menu-panel");
    assert!(
        panel.left() >= sidebar.right(),
        "modal {panel:?} must not overlap expanded sidebar {sidebar:?}"
    );
}

#[gpui::test]
fn narrow_window_wraps_footer_so_all_launch_controls_stay_inside_panel(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.sidebar_style.activity_bar = true;
        view.config.features.acp_chats = true;
        view.endpoints[0].connection.target = ConnectTarget::Local;
        view.chats.program = Program::Found("/opt/sheprd-acp".into());
        view.chats.agents.record(
            &view.endpoints[0].id.clone(),
            vec![Agent::Claude, Agent::Codex],
        );
        view
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    draw(cx);
    cx.update(|window, cx| view.update(cx, |view, cx| view.open_new_space_modal(None, window, cx)));
    draw(cx);

    let panel = bounds(cx, "menu-panel");
    for selector in [
        "new-space-mode-chat",
        "new-space-mode-worktree",
        "new-space-mode-terminal",
        "new-space-backend",
        "new-space-launch",
    ] {
        let control = bounds(cx, selector);
        assert!(
            control.left() >= panel.left()
                && control.right() <= panel.right()
                && control.bottom() <= panel.bottom(),
            "{selector} {control:?} overflowed narrow panel {panel:?}"
        );
    }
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
    let expander = bounds(cx, "new-space-hosts-all");
    cx.simulate_click(expander.center(), Modifiers::none());
    draw(cx);
    cx.simulate_resize(size(px(900.), px(340.)));
    draw(cx);

    let panel = bounds(cx, "menu-panel");
    let body = bounds(cx, "new-space-body");
    let launch = bounds(cx, "new-space-launch");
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
        assert_eq!(selected_agent(view), Some(Agent::Claude));
    });
    cx.simulate_keystrokes("right");
    draw(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(selected_agent(view), Some(Agent::Codex));
    });
    cx.simulate_keystrokes("left");
    draw(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(selected_agent(view), Some(Agent::Claude));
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
        let Some(state) = view.menu.new_space.as_ref() else {
            panic!("new_space modal is not open");
        };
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
        let menu = bounds(cx, "sidebar-menu");
        cx.simulate_click(menu.center(), Modifiers::none());
        draw(cx);
        view.read_with(cx, |view, _| assert_eq!(view.menu.page, Some(Page::Menu)));
    }
}

#[gpui::test]
fn sidebar_menu_records_painted_probe_for_native_smoke_tests(cx: &mut TestAppContext) {
    for footer in [
        DeviceFooter::Always,
        DeviceFooter::Never,
        DeviceFooter::Auto,
    ] {
        let (_, cx) = cx.add_window_view(|window, cx| {
            let mut view = fixture_window(window, cx);
            view.config.sidebar_style.device_footer = footer;
            view
        });
        cx.update(|_, cx| {
            cx.set_global(crate::sidebar::layout_tests::PaintedProbes::default());
        });
        cx.simulate_resize(size(px(900.), px(600.)));
        draw(cx);
        let menu = bounds(cx, "sidebar-menu");
        cx.update(|_, cx| {
            let probes = &cx.global::<crate::sidebar::layout_tests::PaintedProbes>().0;
            let probe = probes
                .get("menu")
                .unwrap_or_else(|| panic!("missing menu painted probe for footer={footer:?}"));
            assert_eq!(probe.bounds, menu);
        });
    }
}
