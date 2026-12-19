use super::{Args, CliError};
use crate::control::protocol::secret::SecretOp;

pub(super) fn parse(args: &mut Args) -> Result<SecretOp, CliError> {
    let verb = args.verb().ok_or(CliError::MissingArgument {
        command: "secret",
        what: "list, vault, open, log, or remove",
    })?;
    let op = match verb.to_str() {
        Some("list") => SecretOp::List {
            worktree: args.flag("--worktree"),
        },
        Some("vault") => SecretOp::Vault,
        Some("open") => SecretOp::Open {
            name: args.optional_text()?,
        },
        Some("log") => SecretOp::Log {
            from: args.text_option("--from")?,
            since: args.number("--since", 0..=u64::MAX)?,
        },
        Some("remove") => SecretOp::Remove {
            name: args.required_text("NAME")?,
            worktree: args.flag("--worktree"),
        },
        _ => return Err(CliError::InvalidValue("secret command")),
    };
    // A pasted value after NAME must not end up in a usage diagnostic.
    args.finish()
        .map_err(|_| CliError::InvalidValue("secret arguments"))?;
    if !op.is_valid() {
        return Err(CliError::InvalidValue(match op {
            SecretOp::Log { .. } => "--from",
            _ => "secret name",
        }));
    }
    Ok(op)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::cli::control::{ControlCommand, parse};

    #[test]
    fn secret_flags_and_operands() {
        for (args, op) in [
            (&["list"][..], SecretOp::List { worktree: false }),
            (&["list", "--worktree"], SecretOp::List { worktree: true }),
            (&["vault"], SecretOp::Vault),
            (&["open"], SecretOp::Open { name: None }),
            (
                &["open", "KEY"],
                SecretOp::Open {
                    name: Some("KEY".into()),
                },
            ),
            (
                &["log", "--since", "12", "--from", "My phone"],
                SecretOp::Log {
                    since: Some(12),
                    from: Some("My phone".into()),
                },
            ),
            (
                &["remove", "KEY", "--worktree"],
                SecretOp::Remove {
                    name: "KEY".into(),
                    worktree: true,
                },
            ),
        ] {
            let rest = args.iter().copied().chain(["--json", "--window", "7"]);
            let parsed = parse("secret".into(), rest.map(Into::into)).unwrap();
            assert!(parsed.json);
            assert_eq!(parsed.window, Some(7));
            assert_eq!(parsed.command, ControlCommand::Secret(op));
        }
        let help = parse("secret".into(), ["--help".into()].into_iter()).unwrap();
        assert_eq!(help.command, ControlCommand::Help(Some("secret")));
    }

    #[test]
    fn accidental_values_are_not_echoed_in_errors() {
        for args in [
            &["private-marker"][..],
            &["open", "KEY=private-marker"],
            &["remove", "KEY", "private-marker"],
        ] {
            let error = parse("secret".into(), args.iter().copied().map(Into::into)).unwrap_err();
            assert!(!error.to_string().contains("private-marker"));
        }
    }

    #[test]
    fn rejects_bad_names_options_and_extra_arguments() {
        for args in [
            &[][..],
            &["read"],
            &["open", "a", "b"],
            &["open", "KEY=value"],
            &["log", "--since", "-1"],
            &["log", "--since", "today"],
            &["log", "--from"],
            &["remove"],
            &["vault", "--worktree"],
            &["list", "--from", "phone"],
            &["remove", "KEY", "--yes"],
        ] {
            assert!(parse("secret".into(), args.iter().copied().map(Into::into)).is_err());
        }
    }
}
