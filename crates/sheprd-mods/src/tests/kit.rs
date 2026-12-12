use super::*;

fn one(tree: &str) -> Node {
    view(tree).unwrap()
}

#[test]
fn a_card_reads_its_parts_and_counts_them() {
    let node = one(
        "ui.card { title = \"Ready\", icon = \"check\", look = \"tiles\",\n\
           footer = { ui.button { label = \"Go\", msg = 1, filled = true } },\n\
           ui.table { columns = { \"PR\", { title = \"Time\", align = \"end\", width = 0.5 } },\n\
             rows = { { \"#1\", ui.badge { text = \"ok\" }, msg = \"one\", selected = true } } },\n\
         }",
    );
    // The card, the table, its two cells, and the button.
    assert_eq!(node.count(), 5);
    let Node::Card(card) = node else {
        panic!("expected a card");
    };
    assert_eq!(card.look, Some(Look::Tiles));
    assert!(matches!(&card.footer[0], Node::Button(button) if button.filled));
    let Node::Table(table) = &card.children[0] else {
        panic!("expected a table");
    };
    assert_eq!((table.columns[0].width, table.columns[1].width), (1., 0.5));
    assert_eq!(table.columns[1].align, Align::End);
    assert_eq!(table.rows[0].selected, Some(true));
    assert_eq!(table.rows[0].msg, Some(Data::from("one")));
}

#[test]
fn values_default_and_stay_in_range() {
    assert!(matches!(
        one("ui.select { id = \"how\", options = { \"Merge\", \"Squash\" } }"),
        Node::Select(choice) if choice.value == "Merge"
    ));
    assert!(matches!(
        one("ui.slider { id = \"n\", max = 10, value = 40 }"),
        Node::Slider(slider) if slider.value == 10. && slider.step == 1.
    ));
    assert!(matches!(
        one("ui.metric { value = 3, label = \"ready\" }"),
        Node::Metric(metric) if metric.value == "3"
    ));
    assert!(matches!(
        one("ui.diagram { source = \"graph LR\\n a --> b\" }"),
        Node::Diagram(diagram) if diagram.language == "mermaid"
    ));
}

#[test]
fn mistakes_name_where_they_are() {
    for (tree, at) in [
        (
            "ui.table { columns = { \"A\", \"B\" }, rows = { { \"1\", \"2\" }, { \"1\" } } }",
            "table.rows[2]",
        ),
        ("ui.table { rows = {} }", "table.columns"),
        ("ui.input { label = \"Note\" }", "input.id"),
        (
            "ui.tabs { id = \"t\", value = \"C\", options = { \"A\" } }",
            "tabs.value",
        ),
        (
            "ui.chart { points = { { label = \"a\", value = -1 } } }",
            "chart.points[1].value",
        ),
        ("ui.slider { id = \"n\", min = 5, max = 5 }", "slider.max"),
        (
            "ui.diagram { source = \"x\", language = \"uml\" }",
            "diagram.language",
        ),
        ("ui.card { look = \"neon\" }", "card.look"),
        (
            "ui.card { footer = { ui.button { label = \"x\" } } }",
            "card.footer[1].button.command",
        ),
    ] {
        assert_eq!(tree_problem(tree).0, at, "{tree}");
    }
}

#[test]
fn a_component_is_tried_before_anyone_clicks_it() {
    let source = |update: &str| {
        format!(
            "local ui = require(\"@sheprd/ui\")\n\
             return sheprd.mod {{ init = function() return {{ how = \"Merge\" }} end,\n\
             update = function(state, msg) {update} end,\n\
             view = function(state) return ui.card {{\n\
               ui.select {{ id = \"how\", value = state.how, options = {{ \"Merge\", \"Squash\" }} }},\n\
               footer = {{ ui.button {{ label = \"Go\", msg = \"go\" }} }} }} end }}"
        )
    };
    let now = SystemTime::UNIX_EPOCH;
    Component::check(
        &source("if msg.id == \"how\" then state.how = msg.value end return state"),
        now,
    )
    .unwrap();
    // `update` runs, but the next view has a value its options lack.
    let fault = Component::check(
        &source("state.how = msg.vlaue or \"Rebase\" return state"),
        now,
    )
    .unwrap_err();
    assert!(fault.msg.is_some());
    let said = fault.to_string();
    assert!(said.contains("after the message { id = \"how\""), "{said}");
    assert!(said.contains("card[1].select.value"), "{said}");
    assert!(Component::check("return 1", now).unwrap_err().msg.is_none());
}
