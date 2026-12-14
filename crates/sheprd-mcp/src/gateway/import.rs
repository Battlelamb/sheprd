//! Read only transport fields. Never copy environment, headers or client tokens.
use super::{Auth, Error, Result, Server};
use serde_json::Value;
use std::{fs::File, io::Read};

pub fn candidates() -> Result<Vec<Server>> {
    Ok(sourced_candidates()?.into_iter().map(|(_, s)| s).collect())
}
pub fn sourced_candidates() -> Result<Vec<(&'static str, Server)>> {
    let home = sheprd_client::local_path::home_dir().ok_or(Error::Invalid)?;
    let mut found = Vec::new();
    for (source, path, key) in [
        ("Claude", ".claude.json", "mcpServers"),
        ("Codex", ".codex/config.toml", "mcp_servers"),
    ] {
        let Ok(file) = File::open(home.join(path)) else {
            continue;
        };
        let mut text = String::new();
        file.take(4_194_305).read_to_string(&mut text)?;
        if text.len() > 4_194_304 {
            continue;
        }
        let value: Value = if path.ends_with(".json") {
            serde_json::from_str(&text)?
        } else {
            toml::from_str(&text)?
        };
        for (name, entry) in value[key].as_object().into_iter().flatten().take(32) {
            if name == "sheprd-gateway"
                || name == "sheprd"
                || entry.get("env").is_some()
                || entry.get("headers").is_some()
            {
                continue;
            }
            let url = entry["url"].as_str().map(String::from);
            let command = entry["command"].as_str().map(String::from);
            let args = match entry.get("args") {
                Some(v) => serde_json::from_value(v.clone())?,
                None => vec![],
            };
            let server = Server {
                name: name.clone(),
                auth: if url.is_some() {
                    Auth::Oauth
                } else {
                    Auth::None
                },
                url,
                command,
                args,
                ..Server::default()
            };
            if server.validate().is_ok() {
                found.push((source, server));
            }
        }
    }
    Ok(found)
}
