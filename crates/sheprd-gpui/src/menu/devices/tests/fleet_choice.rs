use super::*;
use crate::fleet::Fleet;
use sheprd_client::HostKeys;
use sheprd_remote_control::control::fleet::{Kind, MemberView, View};

fn member_view() -> View {
    View {
        tunneled: Vec::new(),
        online: Vec::new(),
        anchor: None,
        follow_parent: None,
        followers: Vec::new(),
        active_relays: Default::default(),
        full: None,
        split: None,
        stuck_since_ms: None,
        fleet: "f".repeat(64),
        me: "me".into(),
        members: vec![MemberView {
            id: "me".into(),
            name: "m4max".into(),
            kind: Kind::Computer,
            admitted_by: None,
        }],
        hosts: Vec::new(),
        removed: 0,
        equivocating: Vec::new(),
        suspended: Vec::new(),
        pending: 0,
        heads: vec!["h1".into()],
        locators: Vec::new(),
        hosted: None,
    }
}

#[gpui::test]
fn add_device_approves_fleet_merge_only_when_checked_and_verified(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        Fleet::install(cx);
        Fleet::set_view(cx, Some(member_view()));
        view.update(cx, |view, cx| {
            // Live fleet member: "Add to your fleet" starts unchecked by default
            // so adding an arbitrary SSH host never silently merges it.
            view.open_add_device(window, cx);
            assert!(!view.menu.add.device_setup.as_ref().unwrap().add_to_fleet);

            // Saving without ticking the box leaves the host unapproved.
            let request = setup::Request::new("colleague@laptop", "Colleague", "").unwrap();
            view.menu.add.device_setup.as_mut().unwrap().step =
                Step::Saving(request, HostProbe::Core);
            view.device_save_succeeded(setup::SaveOutcome::Ready, cx);
            assert!(!Fleet::has_merge_approval(cx, "colleague@laptop"));

            // Ticking the box with strict host keys approves merging on save.
            view.open_add_device(window, cx);
            view.toggle_fleet_choice(cx);
            assert!(view.menu.add.device_setup.as_ref().unwrap().add_to_fleet);
            let request = setup::Request::new("deploy@build-01", "Build", "").unwrap();
            view.menu.add.device_setup.as_mut().unwrap().step =
                Step::Saving(request, HostProbe::Core);
            view.device_save_succeeded(setup::SaveOutcome::Ready, cx);
            assert!(Fleet::has_merge_approval(cx, "deploy@build-01"));

            // Skipping host key verification prevents fleet merge approval even
            // if the user ticked "Add to your fleet" first.
            view.open_add_device(window, cx);
            view.toggle_fleet_choice(cx);
            view.toggle_host_key_choice(cx);
            assert_eq!(
                view.menu.add.device_setup.as_ref().unwrap().host_keys,
                HostKeys::Skip
            );
            let request = setup::Request::new("dev.box.coder", "Coder", "")
                .unwrap()
                .with_host_keys(HostKeys::Skip);
            view.menu.add.device_setup.as_mut().unwrap().step =
                Step::Saving(request, HostProbe::Core);
            view.device_save_succeeded(setup::SaveOutcome::Ready, cx);
            assert!(!Fleet::has_merge_approval(cx, "dev.box.coder"));
        });
    });
}
