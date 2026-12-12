//! The phones' kit (`design/components`): what they run a chat component
//! with. Its fixtures are each app's tests too. Here they also go through
//! the desktop's own reader, which must take what the kit takes.

use super::*;
use crate::{Component, Effect};
use mlua::{Function, Lua, Table, Value};
use serde_json::{Value as Json, json};
use sheprd_luau::{Meter, Policy};
use std::{fs, path::PathBuf};

mod tree;

const KIT: &str = include_str!("../../../../design/components/kit.luau");

pub(super) struct Phone {
    lua: Lua,
    kit: Table,
    meter: Meter,
}

impl Phone {
    pub(super) fn load(source: &str) -> mlua::Result<Self> {
        let limits = sheprd_luau::Limits {
            interrupts: 400_000,
            memory: 4 * 1024 * 1024,
        };
        let meter = Meter::default();
        let lua = sheprd_luau::open(limits, Policy::Interactive, &meter).unwrap();
        let kit: Table = sheprd_luau::text(&lua, KIT, "kit.luau").eval()?;
        sheprd_luau::seal(&lua).unwrap();
        meter.reset();
        sheprd_luau::text(&lua, source, "main.luau").exec()?;
        meter.reset();
        kit.get::<Function>("init")?.call::<()>(())?;
        Ok(Self { lua, kit, meter })
    }

    pub(super) fn view(&self) -> mlua::Result<Json> {
        self.meter.reset();
        let tree: Value = self.kit.get::<Function>("view")?.call(())?;
        Ok(json(&tree))
    }

    pub(super) fn update(&self, msg: &Json) -> mlua::Result<Json> {
        self.meter.reset();
        let msg = data(msg).to_lua(&self.lua)?;
        let effects: Value = self.kit.get::<Function>("update")?.call(msg)?;
        Ok(json(&effects))
    }
}

/// As the apps read the kit's tables: one with no string keys is a list.
fn json(value: &Value) -> Json {
    match value {
        Value::Nil => Json::Null,
        Value::Boolean(value) => json!(value),
        Value::Integer(value) => json!(value),
        Value::Number(value) if value.fract() == 0. => json!(*value as i64),
        Value::Number(value) => json!(value),
        Value::String(value) => json!(value.to_str().unwrap().to_owned()),
        Value::Table(table) => {
            let map: serde_json::Map<_, _> = table
                .pairs::<Value, Value>()
                .map(Result::unwrap)
                .filter_map(|(key, value)| {
                    Some((key.as_string()?.to_str().ok()?.to_owned(), json(&value)))
                })
                .collect();
            if map.is_empty() {
                let items = table.sequence_values::<Value>();
                Json::Array(items.map(|value| json(&value.unwrap())).collect())
            } else {
                Json::Object(map)
            }
        }
        other => panic!("the kit returned {other:?}"),
    }
}

fn data(value: &Json) -> Data {
    match value {
        Json::Null => Data::Nil,
        Json::Bool(value) => Data::Bool(*value),
        Json::Number(value) => value
            .as_i64()
            .map_or_else(|| Data::Number(value.as_f64().unwrap()), Data::Integer),
        Json::String(value) => Data::from(value.as_str()),
        Json::Array(items) => Data::List(items.iter().map(data).collect()),
        Json::Object(map) => Data::Map(
            map.iter()
                .map(|(key, value)| (key.clone(), data(value)))
                .collect(),
        ),
    }
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../design/components/fixtures")
}

/// `UPDATE_FIXTURES=1 cargo test -p sheprd-mods phone` writes what each
/// step's `effects` and `view` are now.
#[test]
fn fixtures_draw_as_recorded_and_on_the_desktop() {
    let mut seen = 0;
    for entry in fs::read_dir(fixtures()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "luau") {
            continue;
        }
        seen += 1;
        let source = fs::read_to_string(&path).unwrap();
        let recorded = path.with_extension("json");
        let steps: Vec<Json> =
            serde_json::from_str(&fs::read_to_string(&recorded).unwrap()).unwrap();
        let phone = Phone::load(&source).unwrap();
        let now = SystemTime::UNIX_EPOCH;
        let mut desktop = Component::load(&source, now).unwrap();
        let mut found = Vec::new();
        for step in &steps {
            let mut drawn = serde_json::Map::new();
            if let Some(msg) = step.get("send") {
                let effects = phone.update(msg).unwrap();
                let desktop = desktop.module.update(&data(msg), now).unwrap();
                assert_eq!(
                    effects,
                    json!(desktop.iter().map(effect).collect::<Vec<_>>())
                );
                drawn.insert("send".into(), msg.clone());
                drawn.insert("effects".into(), effects);
            }
            let view = phone.view().unwrap();
            let desktop = desktop.module.view(&State::default(), now).unwrap();
            assert_eq!(
                view,
                desktop.as_ref().map_or(Json::Null, tree::drawn),
                "{} after {:?}: the phone's tree, then the desktop's",
                path.display(),
                step.get("send")
            );
            drawn.insert("view".into(), view);
            found.push(Json::Object(drawn));
        }
        if std::env::var_os("UPDATE_FIXTURES").is_some() {
            let text = serde_json::to_string_pretty(&found).unwrap() + "\n";
            fs::write(&recorded, text).unwrap();
        } else {
            assert_eq!(found, steps, "{}", path.display());
        }
    }
    assert!(seen >= 3, "{seen} fixtures");
}

fn plain(data: &Data) -> Json {
    let lua = Lua::new();
    json(&data.to_lua(&lua).unwrap())
}

fn effect(effect: &Effect) -> Json {
    let mut found = match effect {
        Effect::Send { summary, data } => {
            json!({ "effect": "send", "summary": summary, "data": plain(data) })
        }
        Effect::Timer { after, msg } => {
            json!({ "effect": "timer", "after": after.as_secs(), "msg": plain(msg) })
        }
        other => panic!("{other:?}"),
    };
    found
        .as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    found
}

/// What the desktop refuses, a phone refuses too, rather than draw it wrong.
#[test]
fn both_refuse_the_same_mistakes() {
    for tree in [
        "ui.metric { label = \"no value\" }",
        "ui.table { columns = { \"A\", \"B\" }, rows = { { \"one\" } } }",
        "ui.table { columns = {} }",
        "ui.chart { points = { { label = \"a\", value = -1 } } }",
        "ui.chart { points = { { label = \"a\", value = 0/0 } } }",
        "ui.select { id = \"a\", value = \"c\", options = { \"a\", \"b\" } }",
        "ui.input {}",
        "ui.slider { id = \"a\", min = 5, max = 1 }",
        "ui.link { label = \"x\", url = \"http://example.com\" }",
        "ui.text { text = \"x\", tone = \"pink\" }",
        "ui.text { text = string.rep(\"x\", 2000) }",
        "ui.button { msg = 1 }",
        "ui.toggle { label = \"x\" }",
        "ui.tooltip { text = \"x\" }",
        "ui.code { text = \" \" }",
        "ui.row { 5 }",
        "ui.row { sheprd.log }",
        "{ type = \"window\" }",
        "(function() local n = ui.spacer() for i = 1, 20 do n = ui.row { n } end return n end)()",
        "(function() local r = ui.column {} for i = 1, 500 do r[i] = ui.spacer() end return r end)()",
        "(function() local t = {} t.a = t return ui.button { label = \"x\", msg = t } end)()",
    ] {
        let source = view_mod(tree);
        assert!(
            Component::load(&source, SystemTime::UNIX_EPOCH).is_err(),
            "desktop: {tree}"
        );
        let phone = Phone::load(&source).unwrap();
        assert!(phone.view().is_err(), "phone: {tree}");
    }
}

#[test]
fn a_component_cannot_reach_the_kit() {
    let source = r#"
        local ui = require("@sheprd/ui")
        assert(not pcall(function() ui.text = nil end))
        assert(not pcall(function() sheprd.mod = nil end))
        assert(not pcall(function() string.find = nil end))
        assert(loadstring == nil and getfenv == nil and collectgarbage == nil)
        function shown() return "its own globals work" end
        return sheprd.mod { view = function() return ui.text(shown()) end }
    "#;
    let phone = Phone::load(source).unwrap();
    assert_eq!(phone.view().unwrap()["text"], "its own globals work");
    assert!(Phone::load("return 1").is_err());
    // A long string used often is refused before it is copied out.
    let source = view_mod(
        "(function() local r = ui.column {} local s = string.rep(\"x\", 8000) \
         for i = 1, 100 do r[i] = ui.code { text = s } end return r end)()",
    );
    let error = Phone::load(&source)
        .unwrap()
        .view()
        .unwrap_err()
        .to_string();
    assert!(error.contains("too much text"), "{error}");
}
