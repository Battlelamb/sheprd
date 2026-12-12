use super::*;

#[test]
fn catalog_uses_get_values_and_never_treats_examples_as_defaults() -> anyhow::Result<()> {
    let (_temp, path, local, _) = files()?;
    let contents = "# My private comment\n[terminal]\nsize = 16\nfallback = ['One', 'Two']\n[chat]\nwrap_code = true\n[devices.abc123]\ntheme = 'Nord'\n";
    fs::write(&local, contents)?;
    let rows = Config::catalog_at(&path)?;
    assert!(rows.windows(2).all(|pair| pair[0].key < pair[1].key));
    for row in &rows {
        assert!(!row.description.is_empty(), "{}", row.key);
        assert!(!row.description.contains("private comment"));
    }
    let find = |key: &str| {
        rows.iter()
            .find(|row| row.key == key)
            .with_context(|| format!("missing {key}"))
    };
    for key in [
        "theme",
        "terminal.size",
        "terminal.fallback",
        "chat.wrap_code",
        "devices.abc123.theme",
    ] {
        let (value, layer) =
            Config::effective_value_at(&path, key)?.context("expected a file value")?;
        let row = find(key)?;
        assert_eq!(row.value.as_ref(), Some(&value));
        assert_eq!(row.source, layer.name());
    }
    assert!(find("terminal.size")?.description.contains("font size"));
    assert!(find("sound.volume")?.description.contains("agent sounds"));
    assert!(find("chat.layout")?.description.contains("bubbles"));
    assert!(
        find("terminal.padding_y")?
            .description
            .contains("padding_y")
    );
    assert!(
        find("usage.providers.openai.api_key")?
            .description
            .contains("Admin API key")
    );
    assert!(
        find("keybindings.new_tab")?
            .description
            .contains("shortcut")
    );
    assert_eq!(find("chat.max_width")?.source, "unset");
    assert_eq!(find("chat.max_width")?.value, None);
    assert!(find("boat.machine_type")?.description.contains("xlarge"));
    assert!(
        !find("cloud.coder.agents")?
            .description
            .contains("git config")
    );
    assert!(find("new_tab").is_err());
    assert!(find("chat.env.GH_HOST").is_err());
    assert_eq!(fs::read_to_string(&local)?, contents);
    assert!(!path.exists());
    Ok(())
}

#[test]
fn bulk_output_masks_secrets_including_nested_fields() -> anyhow::Result<()> {
    let (_temp, path, local, _) = files()?;
    fs::write(
        &local,
        r#"
        [chat.env]
        CUSTOM = "private-value"
        [usage.providers.openai]
        api_key = "private-value"
        [code]
        url = "http://localhost/?tkn=private-value"
        [[github.accounts]]
        token = "private-value"
    "#,
    )?;
    let rows = Config::catalog_at(&path)?;
    for key in [
        "chat.env",
        "usage.providers.openai.api_key",
        "code.url",
        "github.accounts",
    ] {
        let row = rows.iter().find(|row| row.key == key).context(key)?;
        assert!(row.redacted, "{key}");
        assert_eq!(row.source, "local");
        assert!(row.value.is_none());
    }
    assert!(!serde_json::to_string(&rows)?.contains("private-value"));
    Ok(())
}
