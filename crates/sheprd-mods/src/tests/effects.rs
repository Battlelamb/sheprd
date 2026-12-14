use super::*;

fn effect_problem(effects: &str) -> (String, Problem) {
    let main = format!(
        "local ui = require(\"@sheprd/ui\")\n\
         return sheprd.mod {{ update = function(state) return state, {effects} end,\n\
           view = function() return ui.spacer() end }}"
    );
    match load(&main)
        .unwrap()
        .update(&Data::Nil, SystemTime::UNIX_EPOCH)
        .unwrap_err()
    {
        Error::Effect { at, problem } => (at, problem),
        other => panic!("expected an effect error, got {other:?}"),
    }
}

#[test]
fn timers_are_bounded() {
    assert_eq!(
        effect_problem("{ sheprd.timer(0.1, \"x\") }").0,
        "effects[1].after"
    );
    assert_eq!(
        effect_problem("{ sheprd.timer(1e9, \"x\") }").0,
        "effects[1].after"
    );
}

#[test]
fn effects_are_a_short_list_of_known_kinds() {
    assert_eq!(effect_problem("\"run\"").0, "effects");
    assert_eq!(effect_problem("{ { effect = \"exec\" } }").0, "effects[1]");
    assert_eq!(
        effect_problem("{ { effect = \"run\", command = \"new_window\", extra = 1 } }").1,
        Problem::Unknown("extra".to_owned())
    );
    let many = vec!["sheprd.run(\"new_window\")"; 17].join(", ");
    assert_eq!(
        effect_problem(&format!("{{ {many} }}")).1,
        Problem::Entries { limit: 16 }
    );
}

#[test]
fn run_checks_the_command_when_called() {
    let main = format!("sheprd.run(\"rm_rf\")\n{}", view_mod("ui.spacer()"));
    let error = load(&main).unwrap_err();
    assert!(
        format!("{error}").contains("unknown command `rm_rf`"),
        "{error}"
    );
}

#[test]
fn send_hands_a_summary_and_data_to_the_chat() {
    let main = "local ui = require(\"@sheprd/ui\")\n\
         return sheprd.mod { update = function(state, msg)\n\
           return state, { sheprd.send(\"Picked \" .. msg, { variant = msg }) } end,\n\
           view = function() return ui.spacer() end }";
    let effects = load(main)
        .unwrap()
        .update(&Data::String("B".into()), SystemTime::UNIX_EPOCH)
        .unwrap();
    let [Effect::Send { summary, data }] = effects.as_slice() else {
        panic!("one send, got {effects:?}");
    };
    assert_eq!(summary, "Picked B");
    let Data::Map(data) = data else {
        panic!("a map, got {data:?}");
    };
    assert_eq!(data.get("variant"), Some(&Data::String("B".into())));
}

#[test]
fn a_send_needs_something_to_say_and_a_short_summary() {
    assert_eq!(
        effect_problem("{ sheprd.send(\"  \") }"),
        ("effects[1].summary".to_owned(), Problem::Missing)
    );
    assert_eq!(
        effect_problem("{ sheprd.send(string.rep(\"x\", 301)) }").0,
        "effects[1].summary"
    );
    assert_eq!(
        effect_problem("{ sheprd.send(42) }").0,
        "effects[1].summary"
    );
}
