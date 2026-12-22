use super::*;
use crate::machine::install::{self, Progress};
use gpui::{Modifiers, MouseButton};

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
}

fn name(text: &str) -> Name {
    Name::try_from(text.to_owned()).unwrap()
}

/// With nothing installing, the first row offers to make a machine, above
/// the machines there are.
#[gpui::test]
fn the_page_offers_to_make_a_machine_first(cx: &mut TestAppContext) {
    let (_view, cx) = page(cx, vec![listing("one", false)], None);
    let create = cx.debug_bounds("machine-create-menu").unwrap();
    let first = cx.debug_bounds("machine-one-open").unwrap();
    assert!(create.bottom() < first.top());
    assert!(cx.debug_bounds("machine-create-bar").is_none());
    assert!(cx.debug_bounds("machine-create-cancel").is_none());
}

/// A download shows how far it has got, and can be stopped; it cannot be
/// started twice.
#[gpui::test]
fn a_download_shows_its_progress_and_a_stop_button(cx: &mut TestAppContext) {
    install::pretend(
        name("default"),
        Progress::Downloading {
            version: "26.1".to_owned(),
            done: 5_000_000_000,
            total: 15_000_000_000,
        },
    );
    let (_view, cx) = page(cx, Vec::new(), None);
    assert!(cx.debug_bounds("machine-create-menu").is_none());
    assert!(cx.debug_bounds("machine-create-cancel").is_some());
    let bar = cx.debug_bounds("machine-create-bar").unwrap();
    let row = cx.debug_bounds("machine-create-row").unwrap();
    assert!(bar.left() >= row.left() && bar.right() <= row.right());
}

/// A failed install says why, offers another try, and goes when dismissed.
#[gpui::test]
fn a_failed_install_offers_another_try_and_can_be_dismissed(cx: &mut TestAppContext) {
    install::pretend(name("default"), Progress::Failed("No network".to_owned()));
    let (_view, cx) = page(cx, Vec::new(), None);
    assert!(cx.debug_bounds("machine-create").is_some());
    assert!(cx.debug_bounds("machine-create-cancel").is_none());
    click(cx, "machine-create-dismiss");
    assert_eq!(install::progress(), None);
    assert!(cx.debug_bounds("machine-create-dismiss").is_none());
}

#[test]
fn progress_is_a_fraction_of_what_is_known() {
    use super::super::create::fraction;
    assert_eq!(fraction(5, 0), 0.);
    assert_eq!(fraction(5, 10), 0.5);
    assert_eq!(fraction(15, 10), 1.);
}

/// The New machine button opens a list of the kinds this host makes, each
/// with a line on what it downloads.
#[gpui::test]
fn the_new_machine_button_lists_the_kinds_of_machine(cx: &mut TestAppContext) {
    let (view, cx) = page(cx, Vec::new(), None);
    click(cx, "machine-create-menu");
    let open = view.read_with(cx, |view, _| {
        view.dropdown
            .as_ref()
            .map(|open| open.field == crate::settings_window::inputs::DropdownField::NewMachine)
    });
    assert_eq!(open, Some(true));
}

/// A Mac offers macOS first, then Ubuntu, which is not named `default` so
/// `sheprd machine open` keeps finding the first macOS machine.
#[cfg(target_os = "macos")]
#[test]
fn a_mac_offers_macos_then_ubuntu() {
    use super::super::create::Kind;
    assert_eq!(Kind::MENU, [Kind::Macos, Kind::Linux]);
    assert_eq!(Kind::Macos.first_name(), "default");
    assert_eq!(Kind::Linux.first_name(), "ubuntu");
}

#[cfg(target_os = "linux")]
#[test]
fn linux_offers_ubuntu_then_custom_qemu() {
    use super::super::create::Kind;
    assert_eq!(Kind::MENU, [Kind::Linux, Kind::Custom]);
}

/// A name asked for wins; otherwise the first free `default`.
#[test]
fn a_new_name_takes_the_asked_name_or_the_next_free_default() {
    use super::super::create::new_name;
    let taken = |text: &str| text == "default" || text == "ci";
    assert_eq!(new_name(Some(name("work")), taken), Some(name("work")));
    assert_eq!(new_name(Some(name("ci")), taken), Some(name("ci-2")));
    assert_eq!(new_name(None, taken), Some(name("default-2")));
}
