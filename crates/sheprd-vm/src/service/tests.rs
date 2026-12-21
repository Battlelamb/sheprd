#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use super::*;

fn service(state: &str) -> Service {
    Service::in_home(Path::new("/Users/me"), Path::new(state))
}

/// A development build or a test with its own state folder must not take over
/// the machines of the user's app.
#[test]
fn each_state_folder_has_a_service_of_its_own() {
    let usual = service("/Users/me/.local/state/herdr/gpui");
    assert_eq!(usual.label(), LABEL);
    let moved = service("/Users/me/.local/state/sheprd/app");
    assert_eq!(moved.label(), LABEL);
    // A state root of its own keeps its service through the move too.
    assert_eq!(
        service("/srv/state/sheprd/app").label(),
        service("/srv/state/herdr/gpui").label()
    );
    assert_ne!(service("/srv/state/herdr/gpui").label(), LABEL);
    let other = service("/tmp/one/gpui");
    assert!(other.label().starts_with("so.pen.herdr-gpui.vm."));
    assert_ne!(other.label(), service("/tmp/two/gpui").label());
    assert_eq!(other, service("/tmp/one/gpui"));
}

#[test]
fn launchd_reads_the_definition() {
    let contents = service("/tmp/a & b").contents(Path::new("/Apps/<Sheprd>.app/sheprd-vm"));
    let folder = std::env::temp_dir().join(format!("sheprd-vm-plist-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("service.plist");
    fs::write(&file, contents).unwrap();
    let read = Command::new("/usr/bin/plutil")
        .args(["-extract", "ProgramArguments.0", "raw"])
        .arg(&file)
        .output()
        .unwrap();
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&read.stdout).trim(),
        "/Apps/<Sheprd>.app/sheprd-vm"
    );
}

/// The fields of the service's endpoints and sockets have states too.
#[test]
fn only_a_service_that_says_so_is_idle() {
    let print = "gui/501/x = {\n\tactive count = 0\n\tstate = not running\n\n\tendpoints = {\n\t\tstate = running\n\t}\n}\n";
    assert_eq!(Loaded::read(print), Loaded::Idle);
    let print =
        "gui/501/x = {\n\tendpoints = {\n\t\tstate = not running\n\t}\n\tstate = running\n}\n";
    assert_eq!(Loaded::read(print), Loaded::Running);
    assert_eq!(Loaded::read("something new"), Loaded::Running);
}

#[test]
fn the_program_lies_in_the_apps_bundle() {
    assert_eq!(
        program(Path::new("/Applications/Sheprd.app/Contents/MacOS/sheprd")),
        Some(PathBuf::from(
            "/Applications/Sheprd.app/Contents/Helpers/SheprdVM.app/Contents/MacOS/sheprd-vm"
        ))
    );
}
