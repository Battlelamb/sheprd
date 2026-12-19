//! Text and JSON share the same metadata-only projection.
use super::{Context, Output, unexpected};
use crate::control::protocol::{
    Request, Response,
    secret::{Held, Reply, SecretOp, VaultEntry},
};
use sheprd_credentials::vault::{CredentialOrigin, SyncMode};
use sheprd_remote_control::control::vault::Target;

pub(super) fn secret(op: SecretOp, context: &Context) -> crate::Result<Output> {
    match context.call(Request::Secret, op)? {
        Response::Done { message } => Ok(Output::message(message)),
        Response::Secret { reply } => output(&reply),
        response => Err(unexpected(response)),
    }
}

fn target(place: &Target) -> String {
    match place {
        Target::Computer => "computer".into(),
        Target::Workspace { workspace } => format!("workspace {}", workspace.escape_debug()),
    }
}

fn held_line(item: &Held) -> String {
    let folder = item
        .worktree
        .as_deref()
        .map(|path| format!(" ({})", path.escape_debug()))
        .unwrap_or_default();
    format!(
        "{}  {}  {}{folder}  {}  from {}  generation {}",
        item.written,
        item.name.escape_debug(),
        target(&item.target),
        item.dest.escape_debug(),
        item.device.escape_debug(),
        item.generation,
    )
}

fn vault_line(entry: &VaultEntry) -> String {
    let sync = match &entry.sync {
        SyncMode::LocalOnly => "local only".to_owned(),
        SyncMode::Replicate => "replicate".to_owned(),
        SyncMode::BrokeredLease { refresh_owner } => {
            format!("leased from {}", refresh_owner.escape_debug())
        }
    };
    let origin = match &entry.origin {
        CredentialOrigin::User => "user".to_owned(),
        CredentialOrigin::Sheprd { feature, account } => format!(
            "Sheprd {} ({})",
            feature.escape_debug(),
            account.escape_debug()
        ),
    };
    let scope = &entry.scope;
    let mut places = if scope.any_computer {
        "any computer".into()
    } else if scope.computers.is_empty() {
        "ask each time".into()
    } else {
        scope.computers.join(", ")
    };
    if !scope.repositories.is_empty() {
        places.push_str(&format!(" in {}", scope.repositories.join(", ")));
    }
    format!(
        "{}  {}  {}  {sync}  {origin}  deliveries {}  updated {}",
        entry.name.escape_debug(),
        entry.label.escape_debug(),
        places.escape_debug(),
        entry.delivery_count,
        entry.updated,
    )
}

fn output(reply: &Reply) -> crate::Result<Output> {
    let mut lines = Vec::new();
    let empty = match reply {
        Reply::List { held } => {
            lines.extend(held.iter().map(held_line));
            held.is_empty()
        }
        Reply::Vault {
            entries,
            pending_count,
        } => {
            lines.extend(entries.iter().map(vault_line));
            lines.push(format!("Pending: {pending_count}"));
            entries.is_empty()
        }
        Reply::Log { events } => {
            for event in events {
                let request = event
                    .request
                    .as_deref()
                    .map(|id| format!("  request {}", id.escape_debug()))
                    .unwrap_or_default();
                lines.push(format!(
                    "{}  {}  {}  {}  {}  from {}{request}  {}",
                    event.time,
                    event.action.escape_debug(),
                    event.name.escape_debug(),
                    target(&event.target),
                    event.dest.escape_debug(),
                    event.device.escape_debug(),
                    event.result.escape_debug(),
                ));
            }
            events.is_empty()
        }
        Reply::ConfirmationRequired { copies } => {
            lines.push("Removal requires confirmation. No copies were removed.".into());
            lines.extend(copies.iter().map(held_line));
            false
        }
    };
    let output = Output::data(lines.join("\n"), reply)?;
    Ok(if empty { output.nothing() } else { output })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn empty_queries_exit_four_with_structured_output() {
        for reply in [
            Reply::List { held: vec![] },
            Reply::Vault {
                entries: vec![],
                pending_count: 0,
            },
            Reply::Log { events: vec![] },
        ] {
            let out = output(&reply).unwrap();
            assert_eq!(out.status, 4);
            assert_eq!(out.json, serde_json::to_value(&reply).unwrap());
        }
    }

    #[test]
    fn output_drops_unrecognized_fields_and_escapes_controls() {
        let reply = serde_json::from_value(serde_json::json!({
            "kind": "vault", "pending_count": 2, "entries": [{
                "name": "KEY", "label": "app\nlabel", "scope": {"any_computer":true},
                "sync": {"kind":"local_only"}, "origin":{"kind":"user"},
                "delivery_count":1,"updated":42, "sealed":"private-marker",
                "value":"private-marker", "note":"private-marker"
            }]
        }))
        .unwrap();
        let out = output(&reply).unwrap();
        assert_eq!(out.status, 0);
        assert!(out.text.contains("KEY") && out.text.contains("Pending: 2"));
        assert!(!out.text.contains("app\nlabel"));
        assert!(!out.text.contains("private-marker"));
        assert!(!out.json.to_string().contains("private-marker"));
    }

    #[test]
    fn secret_is_discoverable_with_all_verbs_and_common_options() {
        let usage = super::super::help::usage;
        assert!(usage(None).contains("  secret "));
        let help = usage(Some("secret"));
        for verb in ["list", "vault", "open", "log", "remove"] {
            assert!(help.contains(&format!("sheprd secret {verb}")));
        }
        for option in ["--window", "--json", "--worktree", "--from", "--since"] {
            assert!(help.contains(option));
        }
    }
}
