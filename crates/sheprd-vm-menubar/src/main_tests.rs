#![allow(clippy::unwrap_used)]
use super::resolve_broker_binary_from;
use std::fs;

#[test]
fn resolves_broker_binary_from_standalone_and_nested_sheprd_app_bundles() {
    let root = tempfile::tempdir().unwrap();

    // Standalone SheprdVMMenuBar.app layout
    let standalone_dir = root
        .path()
        .join("Standalone/SheprdVMMenuBar.app/Contents/MacOS");
    fs::create_dir_all(&standalone_dir).unwrap();
    let standalone_broker = standalone_dir.join("sheprd-machine-broker");
    let standalone_menubar = standalone_dir.join("sheprd-vm-menubar");
    fs::write(&standalone_broker, b"stub").unwrap();
    fs::write(&standalone_menubar, b"stub").unwrap();
    assert_eq!(
        resolve_broker_binary_from(&standalone_menubar).as_deref(),
        Some(standalone_broker.as_path())
    );

    // Nested Sheprd.app/Contents/Helpers/SheprdVMMenuBar.app layout
    let app = root.path().join("Bundled/Sheprd.app");
    let bundled_broker = app.join("Contents/MacOS/sheprd-machine-broker");
    let nested_menubar =
        app.join("Contents/Helpers/SheprdVMMenuBar.app/Contents/MacOS/sheprd-vm-menubar");
    fs::create_dir_all(bundled_broker.parent().unwrap()).unwrap();
    fs::create_dir_all(nested_menubar.parent().unwrap()).unwrap();
    fs::write(&bundled_broker, b"stub").unwrap();
    fs::write(&nested_menubar, b"stub").unwrap();
    assert_eq!(
        resolve_broker_binary_from(&nested_menubar).as_deref(),
        Some(bundled_broker.as_path())
    );
}
