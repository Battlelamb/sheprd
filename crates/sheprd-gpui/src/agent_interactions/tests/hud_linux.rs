use super::super::hud_linux::{
    EWMH_ALL_DESKTOPS, EWMH_SOURCE_APPLICATION, EwmhAtoms, LinuxWindowTarget, SpacesPlan,
    WmStateAction, X11Error, apply_floating_hud_on_display, apply_spaces_on_display,
    classify_raw_handle, ewmh_root_event_mask, merge_wm_state_property,
    should_write_properties_directly, spaces_plan, wm_desktop_client_message,
    wm_state_client_messages,
};
use super::super::hud_window::wanted_spaces;
use super::*;
use std::{num::NonZeroU32, ptr::NonNull};
use wry::raw_window_handle::{
    AppKitWindowHandle, RawWindowHandle, WaylandWindowHandle, XcbWindowHandle, XlibWindowHandle,
};
use x11rb::protocol::xproto::{EventMask, MapState};

fn sample_atoms() -> EwmhAtoms {
    EwmhAtoms {
        net_wm_state: 300,
        net_wm_state_above: 301,
        net_wm_state_skip_taskbar: 302,
        net_wm_state_skip_pager: 303,
        net_wm_state_sticky: 304,
        net_wm_desktop: 305,
        net_current_desktop: 306,
    }
}

fn sample_interaction(directive: BlockDirective, body: &str) -> ActiveInteraction {
    ActiveInteraction {
        id: "hud-test".to_owned(),
        source: SourceKey {
            window_id: None,
            pane_id: None,
        },
        agent_label: "Agent".to_owned(),
        workspace_label: "repo".to_owned(),
        workspace_root: None,
        entry_id: None,
        source_revision: None,
        directive_index: None,
        parsed: parse::parse_block(directive, "Title", body),
        display_level: EscalationLevel::GlobalHud,
        manual_open: true,
        created_at: Instant::now(),
        snoozed_until: None,
        expires_at: None,
        feedback: None,
        offered: None,
    }
}

#[test]
fn classifies_xcb_xlib_wayland_and_invalid_handles() {
    let xcb = XcbWindowHandle::new(NonZeroU32::new(0x0040_0007).unwrap());
    assert_eq!(
        classify_raw_handle(RawWindowHandle::Xcb(xcb)),
        LinuxWindowTarget::X11(0x0040_0007)
    );

    let xlib = XlibWindowHandle::new(0x0080_0009);
    assert_eq!(
        classify_raw_handle(RawWindowHandle::Xlib(xlib)),
        LinuxWindowTarget::X11(0x0080_0009)
    );

    let zero_xlib = XlibWindowHandle::new(0);
    assert_eq!(
        classify_raw_handle(RawWindowHandle::Xlib(zero_xlib)),
        LinuxWindowTarget::Unsupported
    );

    #[cfg(target_pointer_width = "64")]
    {
        let overflow_xlib = XlibWindowHandle::new(u64::from(u32::MAX) + 1);
        assert_eq!(
            classify_raw_handle(RawWindowHandle::Xlib(overflow_xlib)),
            LinuxWindowTarget::Unsupported
        );
    }

    let wayland = WaylandWindowHandle::new(NonNull::dangling());
    assert_eq!(
        classify_raw_handle(RawWindowHandle::Wayland(wayland)),
        LinuxWindowTarget::Wayland
    );

    let appkit = AppKitWindowHandle::new(NonNull::dangling());
    assert_eq!(
        classify_raw_handle(RawWindowHandle::AppKit(appkit)),
        LinuxWindowTarget::Unsupported
    );
}

#[test]
fn encodes_ewmh_wm_state_actions_and_floating_hud_messages() {
    assert_eq!(WmStateAction::Remove.as_u32(), 0);
    assert_eq!(WmStateAction::Add.as_u32(), 1);
    assert_eq!(WmStateAction::Toggle.as_u32(), 2);

    let atoms = sample_atoms();
    let window = 0x0120_0005;
    let states = atoms.floating_hud_states();
    assert_eq!(
        states,
        [
            atoms.net_wm_state_above,
            atoms.net_wm_state_skip_taskbar,
            atoms.net_wm_state_skip_pager,
        ]
    );

    let messages =
        wm_state_client_messages(window, atoms.net_wm_state, WmStateAction::Add, &states);
    assert_eq!(messages.len(), 2);

    assert_eq!(messages[0].format, 32);
    assert_eq!(messages[0].window, window);
    assert_eq!(messages[0].type_, atoms.net_wm_state);
    assert_eq!(
        messages[0].data.as_data32(),
        [
            1,
            atoms.net_wm_state_above,
            atoms.net_wm_state_skip_taskbar,
            EWMH_SOURCE_APPLICATION,
            0,
        ]
    );

    assert_eq!(messages[1].format, 32);
    assert_eq!(messages[1].window, window);
    assert_eq!(messages[1].type_, atoms.net_wm_state);
    assert_eq!(
        messages[1].data.as_data32(),
        [
            1,
            atoms.net_wm_state_skip_pager,
            0,
            EWMH_SOURCE_APPLICATION,
            0,
        ]
    );

    let mask = ewmh_root_event_mask();
    assert!(mask.contains(EventMask::SUBSTRUCTURE_REDIRECT));
    assert!(mask.contains(EventMask::SUBSTRUCTURE_NOTIFY));
}

#[test]
fn wm_state_client_messages_skips_zero_atoms_and_handles_empty() {
    let atoms = sample_atoms();
    let window = 42;

    assert!(
        wm_state_client_messages(window, atoms.net_wm_state, WmStateAction::Add, &[]).is_empty()
    );
    assert!(
        wm_state_client_messages(window, atoms.net_wm_state, WmStateAction::Add, &[0, 0])
            .is_empty()
    );

    let compacted = wm_state_client_messages(
        window,
        atoms.net_wm_state,
        WmStateAction::Remove,
        &[0, atoms.net_wm_state_sticky, 0, atoms.net_wm_state_above],
    );
    assert_eq!(compacted.len(), 1);
    assert_eq!(
        compacted[0].data.as_data32(),
        [
            0,
            atoms.net_wm_state_sticky,
            atoms.net_wm_state_above,
            EWMH_SOURCE_APPLICATION,
            0,
        ]
    );
}

#[test]
fn encodes_ewmh_desktop_messages_and_spaces_plan() {
    let atoms = sample_atoms();
    let window = 0x0240_0001;

    assert_eq!(
        spaces_plan(HudSpaces::All, Some(2)),
        SpacesPlan {
            sticky_action: WmStateAction::Add,
            desktop: Some(EWMH_ALL_DESKTOPS),
        }
    );
    assert_eq!(
        spaces_plan(HudSpaces::All, None),
        SpacesPlan {
            sticky_action: WmStateAction::Add,
            desktop: Some(EWMH_ALL_DESKTOPS),
        }
    );
    assert_eq!(
        spaces_plan(HudSpaces::Current, Some(3)),
        SpacesPlan {
            sticky_action: WmStateAction::Remove,
            desktop: Some(3),
        }
    );
    assert_eq!(
        spaces_plan(HudSpaces::Current, None),
        SpacesPlan {
            sticky_action: WmStateAction::Remove,
            desktop: None,
        }
    );

    let all_msg = wm_desktop_client_message(window, atoms.net_wm_desktop, EWMH_ALL_DESKTOPS);
    assert_eq!(all_msg.format, 32);
    assert_eq!(all_msg.window, window);
    assert_eq!(all_msg.type_, atoms.net_wm_desktop);
    assert_eq!(
        all_msg.data.as_data32(),
        [0xFFFF_FFFF, EWMH_SOURCE_APPLICATION, 0, 0, 0]
    );

    let current_msg = wm_desktop_client_message(window, atoms.net_wm_desktop, 3);
    assert_eq!(
        current_msg.data.as_data32(),
        [3, EWMH_SOURCE_APPLICATION, 0, 0, 0]
    );
}

#[test]
fn merges_wm_state_property_without_duplicates_or_clobbering() {
    let atoms = sample_atoms();
    let existing = [999, atoms.net_wm_state_above];

    let added = merge_wm_state_property(
        &existing,
        WmStateAction::Add,
        &[
            atoms.net_wm_state_above,
            atoms.net_wm_state_skip_taskbar,
            0,
            atoms.net_wm_state_skip_pager,
        ],
    );
    assert_eq!(
        added,
        vec![
            999,
            atoms.net_wm_state_above,
            atoms.net_wm_state_skip_taskbar,
            atoms.net_wm_state_skip_pager,
        ]
    );

    let removed =
        merge_wm_state_property(&added, WmStateAction::Remove, &[atoms.net_wm_state_above]);
    assert_eq!(
        removed,
        vec![
            999,
            atoms.net_wm_state_skip_taskbar,
            atoms.net_wm_state_skip_pager,
        ]
    );

    let toggled = merge_wm_state_property(
        &removed,
        WmStateAction::Toggle,
        &[atoms.net_wm_state_skip_pager, atoms.net_wm_state_sticky, 0],
    );
    assert_eq!(
        toggled,
        vec![
            999,
            atoms.net_wm_state_skip_taskbar,
            atoms.net_wm_state_sticky,
        ]
    );
}

#[test]
fn writes_direct_properties_only_for_unmapped_or_override_redirect_windows() {
    assert!(should_write_properties_directly(MapState::UNMAPPED, false));
    assert!(should_write_properties_directly(MapState::UNMAPPED, true));
    assert!(!should_write_properties_directly(MapState::VIEWABLE, false));
    assert!(should_write_properties_directly(MapState::VIEWABLE, true));
    assert!(!should_write_properties_directly(
        MapState::UNVIEWABLE,
        false
    ));
}

#[test]
fn wanted_spaces_respects_blocker_precedence_and_empty_default() {
    let progress_current = sample_interaction(BlockDirective::Progress, "percent: 50");
    let progress_all = sample_interaction(BlockDirective::Progress, "spaces: all");
    let blocker_all = sample_interaction(BlockDirective::Urgent, "");
    let blocker_current = sample_interaction(BlockDirective::Urgent, "spaces: current");

    assert_eq!(wanted_spaces(None, &[]), HudSpaces::Current);
    assert_eq!(
        wanted_spaces(Some(&blocker_current), std::slice::from_ref(&progress_all)),
        HudSpaces::Current
    );
    assert_eq!(
        wanted_spaces(Some(&blocker_all), std::slice::from_ref(&progress_current)),
        HudSpaces::All
    );
    assert_eq!(
        wanted_spaces(None, &[progress_current, progress_all]),
        HudSpaces::All
    );
}

#[test]
fn missing_or_unreachable_display_degrades_with_typed_error() {
    let float_err =
        apply_floating_hud_on_display(Some("sheprd-nonexistent-display:999"), 1).unwrap_err();
    assert!(matches!(float_err, X11Error::Connect(_)));

    let spaces_err =
        apply_spaces_on_display(Some("sheprd-nonexistent-display:999"), 1, HudSpaces::All)
            .unwrap_err();
    assert!(matches!(spaces_err, X11Error::Connect(_)));
}
