#![allow(clippy::unwrap_used)]
use super::find_vm_program;
use std::fs;

#[test]
fn finds_vm_program_in_direct_bundle_and_nested_menubar_helper() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("Sheprd.app");
    let vm = app.join("Contents/Helpers/SheprdVM.app/Contents/MacOS/sheprd-vm");
    fs::create_dir_all(vm.parent().unwrap()).unwrap();
    fs::write(&vm, b"stub").unwrap();

    // Direct bundle: Sheprd.app/Contents/MacOS/sheprd-machine-broker
    let broker = app.join("Contents/MacOS/sheprd-machine-broker");
    fs::create_dir_all(broker.parent().unwrap()).unwrap();
    fs::write(&broker, b"stub").unwrap();
    assert_eq!(find_vm_program(&broker).as_deref(), Some(vm.as_path()));

    // Nested helper: Sheprd.app/Contents/Helpers/SheprdVMMenuBar.app/Contents/MacOS/sheprd-vm-menubar
    let menubar = app.join("Contents/Helpers/SheprdVMMenuBar.app/Contents/MacOS/sheprd-vm-menubar");
    fs::create_dir_all(menubar.parent().unwrap()).unwrap();
    fs::write(&menubar, b"stub").unwrap();
    assert_eq!(find_vm_program(&menubar).as_deref(), Some(vm.as_path()));
}
