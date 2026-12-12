//! `sheprd` and `@sheprd/ui` are the API's names; `herdr` and `@herdr/ui`,
//! its names before the rename, must keep loading on the desktop and in the
//! phones' kit, since installed mods and older chat messages use them.

use super::*;
use phone::Phone;

const MODULES: [&str; 2] = ["@sheprd/ui", "@herdr/ui"];
const GLOBALS: [&str; 2] = ["sheprd", "herdr"];

/// Every pairing of a module name and a global name, as a component's source.
fn drawings() -> impl Iterator<Item = String> {
    MODULES.into_iter().flat_map(|module| {
        GLOBALS.into_iter().map(move |global| {
            format!(
                "local ui = require(\"{module}\")\n\
                 return {global}.mod {{\n\
                   view = function() return ui.text(\"hi\") end,\n\
                   update = function(state) return state, {{ {global}.send(\"picked\") }} end,\n\
                 }}"
            )
        })
    })
}

#[test]
fn the_desktop_takes_either_name() {
    for source in drawings() {
        let view = load(&source)
            .unwrap()
            .view(&State::default(), SystemTime::UNIX_EPOCH)
            .unwrap();
        assert_eq!(view, Some(text("hi")), "{source}");
    }
}

#[test]
fn the_phone_kit_takes_either_name() {
    for source in drawings() {
        let phone = Phone::load(&source).unwrap();
        let view = phone.view().unwrap();
        assert_eq!(
            (&view["type"], &view["text"]),
            (&"text".into(), &"hi".into()),
            "{source}"
        );
        let effects = phone.update(&serde_json::json!("go")).unwrap();
        assert_eq!(effects[0]["summary"], "picked", "{source}");
    }
}

#[test]
fn both_globals_are_one_table() {
    let source = "assert(sheprd == herdr)\nreturn sheprd.mod { view = function() end }";
    load(source).unwrap();
    Phone::load(source).unwrap();
}

#[test]
fn the_phone_kit_refuses_other_modules() {
    for module in ["@sheprd/fs", "@herdr/fs", "fs"] {
        let source = format!("require(\"{module}\")\nreturn sheprd.mod {{}}");
        assert!(Phone::load(&source).is_err(), "{module}");
    }
}
