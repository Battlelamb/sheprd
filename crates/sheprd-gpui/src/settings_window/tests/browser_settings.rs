//! Settings > Browser: link target preference, browser skill, Playwright MCP /
//! Browser MCP cards, and Settings > MCP preset improvements.
use super::*;
use crate::config::{LinkTarget, preferences::Preference};
use std::sync::{Arc, Mutex};

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
}

#[gpui::test]
fn browser_page_saves_link_target_and_marks_modified(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.simulate_resize(size(px(960.), px(1400.)));
    let edits = Arc::new(Mutex::new(Vec::new()));
    let captured = edits.clone();
    view.update(cx, |view, cx| {
        view.controls.preference_io = Some(controls::preferences::PreferenceIo::recording(
            move |edit| captured.lock().unwrap().push(edit),
        ));
        view.section = Section::Browser;
        assert!(!view.is_modified("browser-open-links"));
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("browser-open-links").is_some());
    assert!(cx.debug_bounds("browser-skill").is_some());
    let tab_choice = cx
        .debug_bounds("browser-open-links-choice-1")
        .unwrap()
        .center();
    cx.simulate_click(tab_choice, Default::default());
    cx.run_until_parked();
    assert_eq!(
        edits.lock().unwrap().pop(),
        Some(Preference::OpenLinksIn(LinkTarget::BrowserTab))
    );
    view.update(cx, |view, _| {
        view.config.open_links_in = LinkTarget::BrowserTab;
        assert!(view.is_modified("browser-open-links"));
    });
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn browser_page_renders_playwright_and_browsermcp_cards_and_npx_notice(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.simulate_resize(size(px(960.), px(1600.)));
    view.update(cx, |view, cx| {
        view.section = Section::Browser;
        view.gateway.npx_available = Some(false);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("browser-mcp-install-node").is_some());
    assert!(cx.debug_bounds("browser-mcp-playwright").is_some());
    assert!(cx.debug_bounds("browser-mcp-browsermcp").is_some());
    assert!(cx.debug_bounds("browser-mcp-add-playwright").is_some());
    assert!(cx.debug_bounds("browser-mcp-add-browsermcp").is_some());
    assert!(cx.debug_bounds("browser-mcp-install-browsermcp").is_some());
    assert!(cx.debug_bounds("browser-mcp-docs-playwright").is_some());
    assert!(cx.debug_bounds("browser-mcp-docs-browsermcp").is_some());

    // Toggling headless before adding flips the pending Playwright option immediately.
    let headless = cx
        .debug_bounds("browser-mcp-playwright-headless")
        .unwrap()
        .center();
    cx.simulate_click(headless, Default::default());
    view.read_with(cx, |view, _| {
        assert!(view.gateway.playwright_headless);
    });
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn browser_page_blocks_headless_on_untrusted_records_and_ignores_unrelated_names(
    cx: &mut TestAppContext,
) {
    use sheprd_mcp::gateway::{Auth, PLAYWRIGHT, Record, Server};
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.simulate_resize(size(px(960.), px(1600.)));

    // 1. An unrelated HTTP server named `playwright` must not hijack the Browser card.
    let http_record = Record::new(Server {
        name: "playwright".into(),
        url: Some("https://example.com/mcp".into()),
        auth: Auth::Oauth,
        enabled: true,
        ..Server::default()
    });
    view.update(cx, |view, cx| {
        view.section = Section::Browser;
        view.gateway.settings.servers = vec![http_record];
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("browser-mcp-add-playwright").is_some());
    assert!(cx.debug_bounds("browser-mcp-remove-playwright").is_none());

    // 2. An untrusted fleet record matching Playwright must hide the headless toggle
    //    and refuse programmatic headless toggles without full review in Settings > MCP.
    let mut untrusted = Record::new(PLAYWRIGHT.to_server());
    untrusted.shared = true;
    let check_record = untrusted.clone();
    view.update(cx, |view, cx| {
        view.gateway.settings.servers = vec![untrusted];
        view.gateway.settings.approved.clear();
        cx.notify();
    });
    draw(cx);
    assert!(
        cx.debug_bounds("browser-mcp-configure-playwright")
            .is_some()
    );
    assert!(cx.debug_bounds("browser-mcp-playwright-headless").is_none());
    view.update(cx, |view, cx| {
        view.gateway_toggle_headless(check_record, cx);
        assert!(!view.gateway.busy);
    });
}

#[cfg(feature = "mcp")]
#[gpui::test]
fn mcp_page_prefills_browser_presets_with_command_args_and_links(cx: &mut TestAppContext) {
    use sheprd_mcp::gateway::{Auth, BROWSER_MCP, PLAYWRIGHT};
    let (view, cx) = cx.add_window_view(skill_fixture);
    cx.simulate_resize(size(px(960.), px(2200.)));
    view.update(cx, |view, cx| {
        view.section = Section::Mcp;
        // Initialize fields without triggering disk I/O in the headless test fixture.
        if view.gateway.fields.is_empty() {
            for (i, label) in gateway::labels().into_iter().enumerate() {
                view.gateway
                    .fields
                    .push(crate::settings_window::providers::provider_input(
                        move || label.clone(),
                        "",
                        i == 6,
                        &view.config,
                        &view.theme,
                        cx,
                    ));
            }
        }
        view.gateway.npx_available = Some(false);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("mcp-preset-playwright").is_some());
    assert!(cx.debug_bounds("mcp-preset-browsermcp").is_some());
    assert!(cx.debug_bounds("mcp-preset-linear").is_some());

    let browsermcp = cx.debug_bounds("mcp-preset-browsermcp").unwrap().center();
    cx.simulate_click(browsermcp, Default::default());
    draw(cx);
    let expected_npx = if cfg!(windows) { "npx.cmd" } else { "npx" };
    view.read_with(cx, |view, cx| {
        let server = view.gateway_server(cx).unwrap();
        assert_eq!(server.name, BROWSER_MCP.id);
        assert_eq!(server.command.as_deref(), Some(expected_npx));
        assert_eq!(server.args, vec!["-y", "@browsermcp/mcp@2.5.0"]);
        assert_eq!(server.auth, Auth::None);
        assert_eq!(view.gateway.selected_preset, Some(BROWSER_MCP));
    });
    assert!(cx.debug_bounds("mcp-preset-install-browsermcp").is_some());
    assert!(cx.debug_bounds("mcp-preset-docs-browsermcp").is_some());
    assert!(cx.debug_bounds("mcp-preset-install-node").is_some());

    assert_eq!(
        gateway::server_target_summary(&PLAYWRIGHT.to_server()),
        format!("{expected_npx} -y @playwright/mcp@0.0.87")
    );
    assert_eq!(
        gateway::server_target_summary(&BROWSER_MCP.to_server()),
        format!("{expected_npx} -y @browsermcp/mcp@2.5.0")
    );
}
