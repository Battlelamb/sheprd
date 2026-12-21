use sheprd_chat_protocol::Agent;

use super::{
    auth::{
        extract_device_code, extract_url_for_agent, is_authenticated_in, load_env_file,
        methods_for, save_api_key_to, saved_env_in, strip_ansi,
    },
    install::{is_installable, is_installable_unix, unix_install_script},
};

#[test]
fn extracts_urls_and_device_codes_through_ansi() {
    let raw = "\x1b[1mOpen https://auth.openai.com/codex/device and enter code \x1b[32mWDJB-MJHT\x1b[0m.\n";
    let clean = strip_ansi(raw);
    assert_eq!(
        extract_url_for_agent(Agent::Codex, &clean).as_deref(),
        Some("https://auth.openai.com/codex/device")
    );
    assert_eq!(extract_device_code(&clean).as_deref(), Some("WDJB-MJHT"));
}

#[test]
fn rejects_untrusted_or_lookalike_sign_in_urls() {
    assert_eq!(
        extract_url_for_agent(Agent::Claude, "Sign in at https://attacker.example/login"),
        None
    );
    assert_eq!(
        extract_url_for_agent(Agent::Codex, "https://openai.com.evil.example/codex/device"),
        None
    );
    assert_eq!(
        extract_url_for_agent(Agent::Codex, "https://auth.openai.com@evil.example/login"),
        None
    );
    assert_eq!(
        extract_url_for_agent(Agent::Copilot, "https://claude.ai/login"),
        None
    );
    assert_eq!(
        extract_url_for_agent(
            Agent::Copilot,
            "Visit https://github.com/login/device to continue"
        )
        .as_deref(),
        Some("https://github.com/login/device")
    );
    assert_eq!(
        extract_url_for_agent(
            Agent::Claude,
            "Open https://claude.ai/oauth/authorize?client_id=123"
        )
        .as_deref(),
        Some("https://claude.ai/oauth/authorize?client_id=123")
    );
}

#[test]
fn saves_and_reloads_api_key_privately() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let config = home.join(".config/sheprd");
    let dir = config.join("agent-env");
    let path = dir.join("claude.env");
    let var = save_api_key_to(&config, Some(home), Agent::Claude, "sk-ant-test-123")?;
    assert!(!home.join(".herdr").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(dir.metadata()?.permissions().mode() & 0o777, 0o700);
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
    }
    assert!(is_authenticated_in(
        Agent::Claude,
        None,
        Some(&config),
        |_| None
    ));
    assert_eq!(var, "ANTHROPIC_API_KEY");
    let loaded = load_env_file(&path);
    assert_eq!(
        loaded,
        vec![("ANTHROPIC_API_KEY".to_owned(), "sk-ant-test-123".to_owned())]
    );
    Ok(())
}

#[test]
fn api_key_capture_follows_successful_replacement_only() -> Result<(), Box<dyn std::error::Error>> {
    use super::auth::register_api_key_capture;
    use std::sync::{Arc, mpsc};

    let tmp = tempfile::tempdir()?;
    let config = tmp.path();
    let path = config.join("agent-env/opencode.env");
    let (send, received) = mpsc::channel();
    let file = path.clone();
    register_api_key_capture(Some(Arc::new(move |agent, key, value| {
        // Other tests save different agents concurrently.
        if agent == "opencode" {
            let committed = std::fs::read_to_string(&file)
                .is_ok_and(|text| text.lines().any(|line| line == format!("{key}={value}")));
            let _ = send.send((key.to_owned(), committed));
        }
    })));
    let save = |dir, value| save_api_key_to(dir, None, Agent::Opencode, value);
    let first = save(config, "sk-first");
    let failed = save(&path, "sk-failed");
    let other_provider = save(config, "AIza-test");
    let rotated = save(config, "sk-second");
    register_api_key_capture(None);
    save(config, "sk-unregistered")?;
    assert_eq!(first?, "OPENAI_API_KEY");
    assert!(failed.is_err());
    assert_eq!(other_provider?, "GEMINI_API_KEY");
    assert_eq!(rotated?, "OPENAI_API_KEY");
    assert_eq!(
        received.try_iter().collect::<Vec<_>>(),
        [
            ("OPENAI_API_KEY".to_owned(), true),
            ("GEMINI_API_KEY".to_owned(), true),
            ("OPENAI_API_KEY".to_owned(), true),
        ]
    );
    assert_eq!(
        std::fs::read_to_string(path)?,
        "GEMINI_API_KEY=AIza-test\nOPENAI_API_KEY=sk-unregistered\n"
    );
    Ok(())
}

#[test]
fn sheprd_file_supersedes_legacy_keys() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let config = home.join("custom config/sheprd");
    let legacy = home.join(".herdr/agent-env/pi.env");
    let current = config.join("agent-env/pi.env");
    let keys = || saved_env_in(Agent::Pi, Some(home), Some(&config));
    let authenticated = || is_authenticated_in(Agent::Pi, Some(home), Some(&config), |_| None);
    let original = "OPENAI_API_KEY=old\nGEMINI_API_KEY=keep\n";
    std::fs::create_dir_all(home.join(".herdr/agent-env"))?;
    std::fs::write(&legacy, original)?;
    assert_eq!(keys(), load_env_file(&legacy));
    assert!(authenticated());
    assert!(!current.exists());

    save_api_key_to(&config, Some(home), Agent::Pi, "sk-new")?;
    assert_eq!(std::fs::read_to_string(&legacy)?, original);
    assert_eq!(
        keys(),
        vec![
            ("GEMINI_API_KEY".to_owned(), "keep".to_owned()),
            ("OPENAI_API_KEY".to_owned(), "sk-new".to_owned()),
        ]
    );
    assert!(authenticated());

    for contents in [b"".as_slice(), b"invalid", b"\xff"] {
        std::fs::write(&current, contents)?;
        assert!(keys().is_empty());
        assert!(!authenticated());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn remote_key_script_uses_the_hosts_config_root() -> Result<(), Box<dyn std::error::Error>> {
    use std::{io::Write, os::unix::fs::PermissionsExt, process::Stdio};

    let script = super::auth::remote_save_api_key_script(Agent::Claude, "ANTHROPIC_API_KEY");
    for xdg in [None, Some("custom config")] {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let mut cmd = crate::new_command("/bin/sh");
        cmd.args(["-c", &script])
            .env("HOME", home)
            .env_remove("XDG_CONFIG_HOME")
            .stdin(Stdio::piped());
        if let Some(root) = xdg {
            cmd.env("XDG_CONFIG_HOME", home.join(root));
        }
        let mut child = cmd.spawn()?;
        child
            .stdin
            .take()
            .ok_or("missing stdin")?
            .write_all(b"test-key\n")?;
        assert!(child.wait()?.success());
        let dir = home.join(xdg.unwrap_or(".config")).join("sheprd/agent-env");
        let file = dir.join("claude.env");
        assert_eq!(
            std::fs::read_to_string(&file)?,
            "ANTHROPIC_API_KEY=test-key\n"
        );
        assert_eq!(dir.metadata()?.permissions().mode() & 0o777, 0o700);
        assert_eq!(file.metadata()?.permissions().mode() & 0o777, 0o600);
        assert!(!home.join(".herdr").exists());
    }
    Ok(())
}

#[test]
fn every_builtin_agent_has_at_least_one_auth_method() {
    for agent in Agent::ALL {
        assert!(
            !methods_for(*agent).is_empty(),
            "agent {} missing auth methods",
            agent.name()
        );
    }
}

#[test]
fn passive_auth_detects_cli_credentials_and_env() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let no_env = |_: &str| None;

    assert!(!is_authenticated_in(
        Agent::Claude,
        Some(home),
        None,
        no_env
    ));
    assert!(!is_authenticated_in(Agent::Codex, Some(home), None, no_env));
    assert!(!is_authenticated_in(
        Agent::Gemini,
        Some(home),
        None,
        no_env
    ));

    // Standard CLI auth file marks Codex authenticated.
    std::fs::create_dir_all(home.join(".codex"))?;
    std::fs::write(home.join(".codex").join("auth.json"), "{\"token\":\"ok\"}")?;
    assert!(is_authenticated_in(Agent::Codex, Some(home), None, no_env));

    // Env variable marks Gemini authenticated.
    assert!(is_authenticated_in(Agent::Gemini, Some(home), None, |k| {
        (k == "GEMINI_API_KEY").then(|| "AIza-test".to_owned())
    }));

    // Kimi Code CLI default credentials location (~/.kimi-code/credentials/kimi-code.json).
    assert!(!is_authenticated_in(Agent::Kimi, Some(home), None, no_env));
    let kimi_default = home.join(".kimi-code").join("credentials");
    std::fs::create_dir_all(&kimi_default)?;
    std::fs::write(
        kimi_default.join("kimi-code.json"),
        "{\"access_token\":\"ok\"}",
    )?;
    assert!(is_authenticated_in(Agent::Kimi, Some(home), None, no_env));

    // Kimi Code CLI respects KIMI_CODE_HOME override.
    let custom_kimi = tmp.path().join("custom-kimi");
    let custom_creds = custom_kimi.join("credentials");
    std::fs::create_dir_all(&custom_creds)?;
    std::fs::write(
        custom_creds.join("kimi-code.json"),
        "{\"access_token\":\"ok\"}",
    )?;
    let empty_home = tmp.path().join("empty-home");
    std::fs::create_dir_all(&empty_home)?;
    assert!(!is_authenticated_in(
        Agent::Kimi,
        Some(&empty_home),
        None,
        no_env
    ));
    assert!(is_authenticated_in(
        Agent::Kimi,
        Some(&empty_home),
        None,
        |k| { (k == "KIMI_CODE_HOME").then(|| custom_kimi.to_string_lossy().into_owned()) }
    ));

    Ok(())
}

#[test]
fn install_scripts_are_pinned_and_never_pipe_remote_scripts_to_shell() {
    for agent in Agent::ALL {
        if is_installable_unix(*agent) {
            let script = unix_install_script(*agent)
                .unwrap_or_else(|| panic!("missing script for {}", agent.name()));
            assert!(script.contains("SHEPRD_STEP:"));
            assert!(script.contains("$HOME/.local/bin"));
            assert!(
                !script.contains("| bash")
                    && !script.contains("| sh ")
                    && !script.contains("| sh\n")
                    && !script.ends_with("| sh"),
                "script for {} must not pipe unpinned remote code into a shell",
                agent.name()
            );
        } else {
            assert!(unix_install_script(*agent).is_none());
            assert!(!is_installable(*agent));
        }
    }
}

#[cfg(unix)]
#[test]
fn timed_out_install_kills_process_group_without_hanging_on_child_pipes() {
    let mut cmd = crate::new_command("/bin/sh");
    // Spawn a background child that inherits stdout/stderr pipes and sleeps.
    cmd.args(["-c", "sleep 30 & wait"]);
    let started = std::time::Instant::now();
    let res = super::install::run_bounded_command(
        cmd,
        "timeout-test",
        std::time::Duration::from_millis(200),
        |_| {},
    );
    assert!(matches!(res, Err(super::Error::InstallTimedOut(_))));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "timed-out command hung waiting on child pipes"
    );
}
