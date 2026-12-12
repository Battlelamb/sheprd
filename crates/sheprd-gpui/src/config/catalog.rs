//! Read-only settings for `config list` and `config search`. Only the bundled
//! file supplies documentation. An example in a comment is never a value.
use super::{Config, DEFAULT_CONFIG, Feature, edit::Effective};
use crate::{Result, controls, i18n};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};
use toml::Value;

#[derive(Serialize)]
pub(crate) struct Setting {
    pub(crate) key: String,
    pub(crate) description: String,
    pub(crate) value: Option<Value>,
    pub(crate) source: &'static str,
    pub(crate) redacted: bool,
}

impl Config {
    pub(crate) fn catalog() -> Result<Vec<Setting>> {
        Self::catalog_at(&Self::path()?)
    }

    pub(super) fn catalog_at(path: &Path) -> Result<Vec<Setting>> {
        let files = Effective::read(path)?;
        let mut docs = descriptions(&files.merged);
        include_configured(&mut docs, "", &files.merged);
        Ok(docs
            .into_iter()
            .map(|(key, description)| {
                let current = files.get(&key);
                let redacted = current.is_some_and(|(value, _)| sensitive(&key, value));
                Setting {
                    value: current
                        .filter(|_| !redacted)
                        .map(|(value, _)| value.clone()),
                    source: current.map_or("unset", |(_, layer)| layer.name()),
                    key,
                    description,
                    redacted,
                }
            })
            .collect())
    }
}

// Never put a credential in either output format, including one inside an
// array of tables. The code server URL can carry its token in the query.
fn sensitive(key: &str, value: &Value) -> bool {
    let name = key.rsplit('.').next().unwrap_or(key);
    if matches!(key, "chat.env" | "code.url")
        || matches!(name, "session" | "webid")
        || (!value.is_bool() && sheprd_traces::redact::secret_name(name))
    {
        return true;
    }
    match value {
        Value::Array(items) => items.iter().any(|item| sensitive("", item)),
        Value::Table(table) => table.iter().any(|(k, v)| sensitive(k, v)),
        _ => false,
    }
}

// Include overrides added since the example was written. Keep arrays and
// documented map settings whole, just as a lookup by that key would.
fn include_configured(docs: &mut BTreeMap<String, String>, key: &str, value: &Value) {
    if docs.contains_key(key) {
        return;
    }
    if let Some(table) = value.as_table() {
        for (name, child) in table {
            if plain(name) {
                include_configured(docs, &dotted(key, name), child);
            }
        }
    } else {
        docs.insert(
            key.to_owned(),
            "No description in the managed settings file.".into(), // i18n: data
        );
    }
}

fn plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn dotted(section: &str, name: &str) -> String {
    if section.is_empty() {
        name.to_owned()
    } else {
        format!("{section}.{name}")
    }
}

/// The managed file groups adjacent assignments under one comment, sometimes
/// above the section header. Only recognize standalone names and headers, so
/// prose containing an example such as `theme = "Nord"` stays prose.
fn descriptions(merged: &Value) -> BTreeMap<String, String> {
    let mut docs = BTreeMap::new();
    let mut section = "";
    let mut section_doc = String::new();
    let mut comments = Vec::new();
    let mut group = String::new();
    let mut lines = DEFAULT_CONFIG.lines();
    while let Some(line) = lines.next() {
        let text = line.strip_prefix("# ").unwrap_or(line).trim();
        if text == "#" {
            continue;
        }
        if text.is_empty() {
            comments.clear();
            group.clear();
        } else if let Some(header) = text.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
            && header.split('.').all(plain)
        {
            section = header;
            section_doc = comments.join(" ");
            comments.clear();
            group.clear();
            // These examples use arbitrary names supplied by the user.
            if matches!(
                section,
                "chat.env" | "chat.host_agents" | "sidebar.hosts" | "pane_keys"
            ) {
                docs.insert(section.to_owned(), section_doc.clone());
            } else if section.starts_with("devices.")
                && let Some(devices) = merged.get("devices").and_then(Value::as_table)
            {
                // Use real device IDs in place of the example ID.
                for id in devices.keys().filter(|id| plain(id)) {
                    for field in ["theme", "keybindings"] {
                        docs.insert(format!("devices.{id}.{field}"), section_doc.clone());
                    }
                }
            }
        } else if let Some((name, example)) = text.split_once(" = ")
            && plain(name)
            && !example.ends_with([',', '='])
        {
            // Multiline examples contain commands and table fields of their own.
            if matches!(example, "[" | "\"\"\"") {
                let end = if example == "[" { "]" } else { example };
                let _ = lines
                    .by_ref()
                    .find(|line| line.trim_start_matches("# ").trim() == end);
            }
            if !comments.is_empty() {
                group = comments.join(" ");
                comments.clear();
            }
            if docs.contains_key(section)
                || section.starts_with("devices.")
                || matches!(section, "features" | "keybindings")
            {
                continue;
            }
            let description = if group.is_empty() {
                &section_doc
            } else {
                &group
            };
            docs.entry(dotted(section, name))
                .or_insert_with(|| match example.split_once(" # ") {
                    Some((_, note)) => format!("{description} {note}"),
                    None => description.clone(),
                });
        } else if line.starts_with('#') {
            comments.push(text.strip_prefix("# ").unwrap_or(text));
        }
    }
    // The example only shows a selection of shortcuts and build-specific flags.
    for command in controls::COMMANDS {
        docs.insert(
            format!("keybindings.{}", command.name),
            // i18n: data
            format!("Keyboard shortcut for {}.", i18n::command_english(command)),
        );
    }
    for feature in Feature::ALL {
        docs.insert(
            format!("features.{}", feature.key()),
            i18n::english(feature.description_message(), &[]),
        );
    }
    docs
}
