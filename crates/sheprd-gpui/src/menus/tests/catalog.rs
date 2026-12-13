use super::*;
use std::collections::HashSet;

fn collect(items: &[MenuItem], found: &mut HashSet<Command>) {
    for item in items {
        match item {
            MenuItem::Submenu(menu) => collect(&menu.items, found),
            MenuItem::Action { action, .. } => {
                if let Some(run) = action.as_any().downcast_ref::<RunCommand>() {
                    assert!(found.insert(run.command), "duplicate {:?}", run.command);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn desktop_menus_cover_the_applicable_command_catalog_once() {
    let config = Config::default();
    let mut found = HashSet::new();
    for menu in menus(&config) {
        collect(&menu.items, &mut found);
    }
    for info in crate::controls::COMMANDS {
        let expected = match info.command {
            // Native actions, or demo presets instead of a single command.
            Command::Quit | Command::Logs | Command::TryDemo | Command::DemoJournal => false,
            Command::OpenMachine | Command::NewMachine => cfg!(target_os = "linux"),
            Command::TakeTour => config.features.onboarding_tour,
            _ => true,
        };
        assert_eq!(found.contains(&info.command), expected, "{}", info.name);
    }
}
