use super::*;

mod xwayland;

fn sample() -> Vec<Setting> {
    vec![
        Setting {
            key: "terminal.size".into(),
            description: "Font size in logical pixels.".into(),
            value: Some(toml::Value::Integer(16)),
            source: "local",
            redacted: false,
        },
        Setting {
            key: "theme".into(),
            description: "Color scheme.".into(),
            value: Some(toml::Value::String("Nord".into())),
            source: "default",
            redacted: false,
        },
    ]
}

#[test]
fn list_and_search_show_the_same_values_and_descriptions() -> anyhow::Result<()> {
    let all = list(sample(), "")?;
    assert!(all.text().contains("theme = \"Nord\"  [default]"));
    let found = list(sample(), "PIXELS  TerMinal")?;
    assert_eq!(
        found.text(),
        "terminal.size = 16  [local]\n    Font size in logical pixels."
    );
    assert_eq!(found.json, json!([all.json[0]]));
    assert_eq!(found.json[0]["value"], 16);
    assert_eq!(found.json[0]["source"], "local");
    Ok(())
}

#[test]
fn help_lists_both_discovery_commands() {
    let help = crate::control::client::help::usage(Some("config"));
    assert!(help.contains("sheprd config list"));
    assert!(help.contains("sheprd config search QUERY"));
}

#[test]
fn missing_and_masked_values_are_distinct() -> anyhow::Result<()> {
    let mut rows = sample();
    rows[0].value = None;
    rows[0].redacted = true;
    rows[1].value = None;
    rows[1].source = "unset";
    let output = list(rows, "")?;
    assert!(
        output
            .text()
            .contains("terminal.size = <redacted>  [local]")
    );
    assert!(output.text().contains("theme = <unset>"));
    assert_eq!(output.json[0]["redacted"], true);
    assert_eq!(output.json[1]["redacted"], false);
    Ok(())
}

#[test]
fn search_skips_values_and_reports_no_matches() -> anyhow::Result<()> {
    let empty = list(sample(), "Nord")?;
    assert_eq!(empty.status, crate::control::client::exit::NOTHING);
    assert_eq!(empty.json, json!([]));
    assert_eq!(empty.text(), "No matching settings.");
    Ok(())
}
