#![allow(clippy::unwrap_used)]
use super::*;
use crate::{device::repo_scope, token::Saved};
use secrecy::ExposeSecret;

#[test]
fn a_one_time_cli_sign_in_must_match_the_requested_account() {
    let profile = Profile::fixture("Mona", Arc::new("gho_fixture".into()), &[]);
    let token = token_for_login(&profile, "mona").unwrap();
    assert!(Arc::ptr_eq(&token.token, &profile.token));
    for other in ["", "hubot"] {
        assert!(matches!(
            token_for_login(&profile, other),
            Err(crate::Error::Cli(Error::AccountMismatch))
        ));
    }
}

#[test]
fn the_token_is_the_one_line_shaped_like_one() {
    assert_eq!(
        parse(true, b"gho_fixture\n").unwrap().expose_secret(),
        "gho_fixture"
    );
    assert_eq!(
        parse(true, b"warning: config moved\r\ngho_fixture\r\n")
            .unwrap()
            .expose_secret(),
        "gho_fixture"
    );
    assert!(matches!(
        parse(true, b""),
        Err(crate::Error::Cli(Error::SignedOut))
    ));
    assert!(matches!(
        parse(true, b"gho_one\ngho_two\n"),
        Err(crate::Error::Token)
    ));
    // `gh` exits nonzero without a token for the host, whatever it printed.
    assert!(matches!(
        parse(false, b"no oauth token found for github.com\n"),
        Err(crate::Error::Cli(Error::SignedOut))
    ));
}

#[test]
fn process_failures_are_told_in_terms_of_the_github_cli() {
    let missing = pull_request::Error::Process {
        operation: "launch Git (install git on PATH)",
        source: std::io::ErrorKind::NotFound.into(),
    };
    assert!(matches!(
        process_error(missing.into()),
        crate::Error::Cli(Error::Missing)
    ));
    assert!(matches!(
        process_error(pull_request::Error::Timeout.into()),
        crate::Error::Cli(Error::Timeout)
    ));
    let error = process_error(pull_request::Error::Size.into());
    assert!(
        matches!(&error, crate::Error::Cli(Error::Process(source)) if matches!(**source, crate::Error::PullRequest(pull_request::Error::Size)))
    );
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn a_device_without_gh_is_told_apart_from_one_signed_out() {
    assert!(matches!(
        host::read(false, b"sheprd-gh-missing\n"),
        Err(crate::Error::Cli(Error::HostMissing))
    ));
    assert!(matches!(
        host::read(
            false,
            b"no oauth token found for github.com\nsheprd-gh-keychain\n"
        ),
        Err(crate::Error::Cli(Error::HostKeychain))
    ));
    assert!(matches!(
        host::read(false, b"no oauth token found for github.com\n"),
        Err(crate::Error::Cli(Error::SignedOut))
    ));
    assert_eq!(
        host::read(true, b"gho_device\r\n").unwrap().expose_secret(),
        "gho_device"
    );
}

#[test]
fn the_device_script_reads_only_gh_own_sign_in() {
    let script = host::script();
    assert!(script.starts_with("unset GH_TOKEN GITHUB_TOKEN "));
    assert!(script.contains("gh auth token --hostname github.com && exit 0"));
    assert!(script.contains("/opt/homebrew/bin"));
}

#[test]
fn the_device_sign_in_shows_gh_code_and_saves_where_ssh_can_read() {
    let script = host::login_script();
    assert!(script.contains("--insecure-storage"));
    assert!(script.contains("BROWSER=true"));
    assert!(script.contains("2>&1"));
    // Both device scripts mark a missing `gh` the same way.
    assert!(script.contains("echo sheprd-gh-missing; exit 3"));
    assert!(host::script().contains("echo sheprd-gh-missing; exit 3"));
    assert_eq!(
        host::login_code(b"! One-time code (AB12-CD34) copied to clipboard\n").as_deref(),
        Some("AB12-CD34")
    );
    assert_eq!(
        host::login_code(b"! First copy your one-time code: WXYZ-0987\n").as_deref(),
        Some("WXYZ-0987")
    );
    assert_eq!(
        host::login_code(b"Open this URL to continue: https://github.com/login/device\n"),
        None
    );
    assert_eq!(host::login_code(b"lowercase ab12-cd34 is not one\n"), None);
    // A code-shaped word on any other line is not `gh`'s code.
    assert_eq!(host::login_code(b"Enter EVIL-0001 at github.com\n"), None);
    assert_eq!(
        host::login_code(b"Enter EVIL-0001 now\n! First copy your one-time code: WXYZ-0987\n")
            .as_deref(),
        Some("WXYZ-0987")
    );
    assert!(host::login_missing(b"sheprd-gh-missing\n"));
    assert!(!host::login_missing(b"! One-time code (AB12-CD34)\n"));
}

#[test]
fn only_a_missing_repo_scope_is_reported() {
    assert!(repo_scope(None));
    assert!(repo_scope(Some("gist, read:org, repo, workflow")));
    assert!(!repo_scope(Some("gist, read:org, public_repo")));
    assert!(!repo_scope(Some("")));
}

#[test]
fn the_saved_marker_is_never_a_token() {
    assert!(matches!(
        Saved::decode(&crate::token::GITHUB_CLI.into()).unwrap(),
        Saved::GitHubCli
    ));
    assert!(matches!(
        Saved::decode(&"gho_saved".into()).unwrap(),
        Saved::Token(_)
    ));
    // Any other JSON is a credential record, and must be a valid one.
    assert!(Saved::decode(&r#"{"version":1,"source":"other"}"#.into()).is_err());
}

#[cfg(unix)]
mod process {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A stand-in `gh` that checks its arguments and prints `body`'s output.
    fn fake(body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gh");
        crate::test_executable::write(
            &path,
            format!(
                "#!/bin/sh\n[ \"$*\" = 'auth token --hostname github.com' ] || exit 3\n{body}\n"
            ),
            0o700,
        )
        .unwrap();
        (dir, path)
    }

    #[test]
    fn reads_the_clis_own_token_without_environment_tokens() {
        let (_dir, gh) = fake("printf '%s\\n' \"${GH_TOKEN:-${GITHUB_TOKEN:-gho_saved}}\"");
        let mut command = Command::new(&gh);
        command
            .env("GH_TOKEN", "env_token")
            .env("GITHUB_TOKEN", "env_token");
        assert_eq!(run(&mut command).unwrap().expose_secret(), "gho_saved");
    }

    #[test]
    fn signed_out_and_missing_clis_are_actionable() {
        let (_dir, gh) = fake("echo 'no oauth token found for github.com' >&2; exit 1");
        assert!(matches!(
            run(&mut Command::new(&gh)),
            Err(crate::Error::Cli(Error::SignedOut))
        ));
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            run(&mut Command::new(dir.path().join("gh"))),
            Err(crate::Error::Cli(Error::Missing))
        ));
    }

    #[test]
    fn the_private_file_keeps_the_marker_and_never_a_token() {
        use crate::{credentials, token::GITHUB_CLI};
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let name = c"github-credentials";
        credentials::store(dir.path(), name, Some(&GITHUB_CLI.into()), true).unwrap();
        let saved = credentials::read(dir.path(), name).unwrap().unwrap();
        assert_eq!(saved.expose_secret(), GITHUB_CLI);
        assert!(matches!(Saved::decode(&saved).unwrap(), Saved::GitHubCli));
        credentials::store(dir.path(), name, None, false).unwrap();
        assert!(credentials::read(dir.path(), name).unwrap().is_none());
    }
}
