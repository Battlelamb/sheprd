//! `config`: the settings files, read and changed here. The app's config
//! watcher reloads saved changes. Window backend changes take effect on
//! restart. Only `reload` and the font check in `check` contact the app.
use super::{Context, Output, not_running, refused, settings};
use crate::{
    cli::control::ConfigCommand,
    config::{Config, Setting, daemon_config_path, parse_value},
    control::{
        ErrorCode,
        protocol::{
            Request,
            settings::{Reply, SettingsOp},
        },
    },
};
use serde_json::json;

const LOCAL: &str = "config-gpui.local.toml";

pub(in crate::control::client) fn config(
    command: ConfigCommand,
    context: &Context,
) -> crate::Result<Output> {
    match command {
        ConfigCommand::Path => paths(),
        ConfigCommand::List => list(Config::catalog()?, ""),
        ConfigCommand::Search(query) => list(Config::catalog()?, &query),
        ConfigCommand::Get(key) => get(&key),
        ConfigCommand::Set { key, value } => {
            let value = parse_value(&value);
            Config::set_key(&key, value.clone())?;
            Ok(saved(&key, Some(&value)))
        }
        ConfigCommand::Unset(key) => Ok(if Config::unset_key(&key)? {
            saved(&key, None)
        } else {
            Output::message(format!("{key} is not set in {LOCAL}")).nothing()
        }),
        ConfigCommand::Reload => context.act(Request::Settings, SettingsOp::ReloadConfig),
        ConfigCommand::Check => check(context),
    }
}

fn saved(key: &str, value: Option<&toml_edit::Value>) -> Output {
    let change = match value {
        Some(value) => format!("{key} = {} in {LOCAL}", value.to_string().trim()),
        None => format!("Removed {key} from {LOCAL}"),
    };
    if key == "use_xwayland" {
        let warning = if value.and_then(toml_edit::Value::as_bool) == Some(true) {
            " All Sheprd windows will use XWayland when available. Other apps on the same X11 display may see window contents and record keystrokes, including terminal passwords."
        } else {
            ""
        };
        return Output::message(format!(
            "{change}. Quit and reopen Sheprd to apply this change on Wayland.{warning}"
        ));
    }
    let effect = if value.is_some() {
        "Sheprd applies it at once"
    } else {
        "the default applies"
    };
    Output::message(format!("{change}; {effect}"))
}

fn paths() -> crate::Result<Output> {
    let managed = Config::path()?;
    let local = Config::local_path()?;
    let herdr = daemon_config_path(sheprd_client::local_var);
    Output::data(
        format!(
            "{}\n    your settings, which Sheprd also saves its choices to\n{}\n    the defaults, rewritten by each version\n{}\n    Herdr's own config, of which Sheprd honors a few keys",
            local.display(),
            managed.display(),
            herdr.display(),
        ),
        &json!({
            "local": local.display().to_string(),
            "managed": managed.display().to_string(),
            "herdr": herdr.display().to_string(),
        }),
    )
}

fn get(key: &str) -> crate::Result<Output> {
    let Some((value, layer)) = Config::effective_value(key)? else {
        return Err(refused(
            ErrorCode::NotFound,
            format!("{key} is not set; config-gpui.toml lists every setting"),
        ));
    };
    let source = layer.name();
    Output::data(
        value.to_string(),
        &json!({ "key": key, "value": value, "source": source }),
    )
}

fn list(mut settings: Vec<Setting>, query: &str) -> crate::Result<Output> {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    if !words.is_empty() {
        settings.retain(|setting| {
            let text = format!("{} {}", setting.key, setting.description).to_lowercase();
            words.iter().all(|word| text.contains(word))
        });
    }
    if settings.is_empty() {
        return Ok(Output::data("No matching settings.", &settings)?.nothing());
    }
    let text = settings
        .iter()
        .map(|setting| {
            let value = match &setting.value {
                Some(value) => format!("{value}  [{}]", setting.source),
                None if setting.redacted => format!("<redacted>  [{}]", setting.source),
                None => "<unset>".to_owned(),
            };
            format!("{} = {value}\n    {}", setting.key, setting.description)
        })
        .collect::<Vec<_>>()
        .join("\n");
    Output::data(text, &settings)
}

/// The problems loading would find, and the configured fonts the running
/// app does not have. Problems are an error, so the exit status is 1.
fn check(context: &Context) -> crate::Result<Output> {
    let mut problems = Vec::new();
    match Config::check_files() {
        Ok(config) => problems.extend(config.diagnostic()),
        Err(error) => problems.push(error.to_string()),
    }
    let fonts_checked = match settings(context, SettingsOp::CheckConfig) {
        Ok(Reply::Config { missing_fonts }) => {
            if !missing_fonts.is_empty() {
                problems.push(format!(
                    "Configured fonts not installed: {}",
                    missing_fonts.join(", ")
                ));
            }
            true
        }
        Ok(reply) => {
            return Err(super::unexpected(
                crate::control::protocol::Response::Settings { reply },
            ));
        }
        // No app, or no window to ask: the files alone were checked.
        Err(error)
            if not_running(&error)
                || matches!(
                    error,
                    crate::Error::Control(crate::control::Error::Rejected {
                        code: ErrorCode::NoWindow,
                        ..
                    })
                ) =>
        {
            false
        }
        Err(error) => return Err(error),
    };
    let fonts = if fonts_checked {
        ""
    } else {
        "\nFonts were not checked: that needs a running Sheprd window."
    };
    if problems.is_empty() {
        return Ok(Output::message(format!("No problems found{fonts}")));
    }
    Err(refused(
        ErrorCode::Failed,
        format!("{}{fonts}", problems.join("\n")),
    ))
}

#[cfg(test)]
mod tests;
