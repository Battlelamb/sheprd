use std::path::PathBuf;

use sheprd_chat_protocol::Agent;

use super::{plan::merge_search_paths, *};

#[test]
fn detects_npm_bun_pnpm_volta_and_claude_self_update() {
    // Standard npm prefix under ~/.local (as installed by Sheprd).
    let plan = plan_for_paths(
        Agent::Codex,
        PathBuf::from("/home/alice/.local/bin/codex"),
        &PlanInputs {
            canonical: Path::new("/home/alice/.local/lib/node_modules/@openai/codex/bin/codex.js"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        plan.method,
        UpdateMethod::Npm {
            package: "@openai/codex".into(),
            prefix: Some(PathBuf::from("/home/alice/.local")),
        }
    );
    assert!(plan.method.allows_background_auto_update());

    // npm global inside mise's node prefix is updated via npm, NOT `mise upgrade node`.
    let mise_node = MiseTool {
        tool: "node".into(),
        install_path: PathBuf::from("/home/alice/.local/share/mise/installs/node/22.0.0"),
        requested_version: Some("latest".into()),
    };
    let gemini = plan_for_paths(
        Agent::Gemini,
        PathBuf::from("/home/alice/.local/share/mise/installs/node/22.0.0/bin/gemini"),
        &PlanInputs {
            canonical: Path::new(
                "/home/alice/.local/share/mise/installs/node/22.0.0/lib/node_modules/@google/gemini-cli/dist/index.js",
            ),
            mise_tools: std::slice::from_ref(&mise_node),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        gemini.method,
        UpdateMethod::Npm {
            package: "@google/gemini-cli".into(),
            prefix: Some(PathBuf::from(
                "/home/alice/.local/share/mise/installs/node/22.0.0"
            )),
        }
    );

    // Claude inside node_modules delegates to `claude update` so its postinstall binary setup runs.
    let claude = plan_for_paths(
        Agent::Claude,
        PathBuf::from("/home/alice/.local/share/mise/installs/node/22.0.0/bin/claude"),
        &PlanInputs {
            canonical: Path::new(
                "/home/alice/.local/share/mise/installs/node/22.0.0/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
            ),
            mise_tools: std::slice::from_ref(&mise_node),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        claude.method,
        UpdateMethod::SelfUpdate {
            program: PathBuf::from("/home/alice/.local/share/mise/installs/node/22.0.0/bin/claude"),
            args: vec!["update".into()],
        }
    );

    // Bun global install (safe in background with --ignore-scripts).
    let bun_codex = plan_for_paths(
        Agent::Codex,
        PathBuf::from("/home/alice/.bun/bin/codex"),
        &PlanInputs {
            canonical: Path::new(
                "/home/alice/.bun/install/global/node_modules/@openai/codex/bin/codex.js",
            ),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        bun_codex.method,
        UpdateMethod::Bun {
            package: "@openai/codex".into()
        }
    );
    assert!(bun_codex.method.allows_background_auto_update());

    // pnpm global install (safe in background with --ignore-scripts).
    let pnpm_copilot = plan_for_paths(
        Agent::Copilot,
        PathBuf::from("/home/alice/.local/share/pnpm/copilot"),
        &PlanInputs {
            canonical: Path::new(
                "/home/alice/.local/share/pnpm/global/5/node_modules/@github/copilot/bin/copilot.js",
            ),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        pnpm_copilot.method,
        UpdateMethod::Pnpm {
            package: "@github/copilot".into()
        }
    );
    assert!(pnpm_copilot.method.allows_background_auto_update());

    // Volta install (no --ignore-scripts flag: restricted to manual updates).
    let volta_pi = plan_for_paths(
        Agent::Pi,
        PathBuf::from("/home/alice/.volta/bin/pi"),
        &PlanInputs {
            canonical: Path::new(
                "/home/alice/.volta/tools/image/packages/@mariozechner/pi-coding-agent/lib/node_modules/@mariozechner/pi-coding-agent/dist/cli.js",
            ),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        volta_pi.method,
        UpdateMethod::Volta {
            package: "@mariozechner/pi-coding-agent".into()
        }
    );
    assert!(!volta_pi.method.allows_background_auto_update());
}

#[test]
fn resolves_windows_npm_cmd_launchers_and_sibling_node_modules() {
    let dir = tempfile::tempdir().unwrap();
    let npm_dir = dir.path().join("npm");
    std::fs::create_dir_all(&npm_dir).unwrap();

    // Standard Windows npm `.cmd` shim pointing into `node_modules\@google\gemini-cli\...`
    let gemini_cmd = npm_dir.join("gemini.cmd");
    std::fs::write(
        &gemini_cmd,
        "@ECHO off\r\n\"%_prog%\" \"%dp0%\\node_modules\\@google\\gemini-cli\\dist\\index.js\" %*\r\n",
    )
    .unwrap();
    let resolved = resolve_npm_launcher(&gemini_cmd, Agent::Gemini).unwrap();
    assert_eq!(
        resolved,
        (Some(npm_dir.clone()), "@google/gemini-cli".into())
    );

    // Planning uses `launcher_npm` even when canonical path stays outside `node_modules`.
    let plan = plan_for_paths(
        Agent::Gemini,
        gemini_cmd.clone(),
        &PlanInputs {
            canonical: &gemini_cmd,
            launcher_npm: Some(resolved),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        plan.method,
        UpdateMethod::Npm {
            package: "@google/gemini-cli".into(),
            prefix: Some(npm_dir.clone()),
        }
    );

    // Sibling `node_modules/<pkg>/package.json` fallback when launcher is not a text shim.
    let codex_bin = npm_dir.join("codex.exe");
    std::fs::write(&codex_bin, [0u8, 159, 146, 150]).unwrap();
    let codex_pkg_dir = npm_dir.join("node_modules").join("@openai").join("codex");
    std::fs::create_dir_all(&codex_pkg_dir).unwrap();
    std::fs::write(codex_pkg_dir.join("package.json"), "{}").unwrap();
    assert_eq!(
        resolve_npm_launcher(&codex_bin, Agent::Codex),
        Some((Some(npm_dir), "@openai/codex".into()))
    );
}

#[test]
fn resolve_manager_program_prefers_windows_cmd_over_extensionless_shim() {
    let dir = tempfile::tempdir().unwrap();
    // Standard Windows Node install ships both an extensionless POSIX `npm`
    // script and `npm.cmd`; Windows must pick `npm.cmd`.
    std::fs::write(dir.path().join("npm"), "#!/bin/sh\n").unwrap();
    std::fs::write(dir.path().join("npm.cmd"), "@ECHO off\r\n").unwrap();
    let path = std::env::join_paths([dir.path()]).unwrap();
    assert_eq!(
        resolve_manager_program("npm", path.as_os_str(), true),
        dir.path().join("npm.cmd")
    );
    // When missing from PATH on Windows, npm and pnpm still fall back to `.cmd`.
    let empty = tempfile::tempdir().unwrap();
    let empty_path = std::env::join_paths([empty.path()]).unwrap();
    assert_eq!(
        resolve_manager_program("npm", empty_path.as_os_str(), true),
        PathBuf::from("npm.cmd")
    );
    assert_eq!(
        resolve_manager_program("pnpm", empty_path.as_os_str(), true),
        PathBuf::from("pnpm.cmd")
    );
}

#[test]
fn detects_homebrew_formula_and_cask_as_manual_only() {
    let formula = plan_for_paths(
        Agent::Codex,
        PathBuf::from("/opt/homebrew/bin/codex"),
        &PlanInputs {
            canonical: Path::new("/opt/homebrew/Cellar/codex/0.177.0/bin/codex"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        formula.method,
        UpdateMethod::HomebrewFormula {
            formula: "codex".into()
        }
    );
    assert!(!formula.method.allows_background_auto_update());

    let cask = plan_for_paths(
        Agent::Claude,
        PathBuf::from("/opt/homebrew/bin/claude"),
        &PlanInputs {
            canonical: Path::new("/opt/homebrew/Caskroom/claude-code/2.1.332/claude"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        cask.method,
        UpdateMethod::HomebrewCask {
            cask: "claude-code".into()
        }
    );
    assert!(!cask.method.allows_background_auto_update());
}

#[test]
fn detects_mise_shims_respects_pins_and_never_bypasses_when_unresolved() {
    let tools = vec![
        MiseTool {
            tool: "codex".into(),
            install_path: PathBuf::from("/home/alice/.local/share/mise/installs/codex/0.177.3"),
            requested_version: Some("latest".into()),
        },
        MiseTool {
            tool: "github:sst/opencode".into(),
            install_path: PathBuf::from(
                "/home/alice/.local/share/mise/installs/github-sst-opencode/1.18.35",
            ),
            requested_version: Some("1.18.35".into()),
        },
    ];

    // Shim symlink pointing to `/usr/bin/mise`, resolved via `mise which`.
    let codex = plan_for_paths(
        Agent::Codex,
        PathBuf::from("/home/alice/.local/share/mise/shims/codex"),
        &PlanInputs {
            canonical: Path::new("/usr/bin/mise"),
            mise_which: Some(Path::new(
                "/home/alice/.local/share/mise/installs/codex/0.177.3/bin/codex",
            )),
            mise_tools: &tools,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        codex.method,
        UpdateMethod::Mise {
            tool: "codex".into()
        }
    );

    // Pinned opencode shim resolved through `mise which` is skipped as pinned.
    let pinned = plan_for_paths(
        Agent::Opencode,
        PathBuf::from("/home/alice/.local/share/mise/shims/opencode"),
        &PlanInputs {
            canonical: Path::new("/usr/bin/mise"),
            mise_which: Some(Path::new(
                "/home/alice/.local/share/mise/installs/github-sst-opencode/1.18.35/opencode",
            )),
            mise_tools: &tools,
            ..Default::default()
        },
    );
    assert_eq!(
        pinned,
        Err(SkipReason::PinnedInMise {
            tool: "github:sst/opencode".into(),
            version: "1.18.35".into(),
        })
    );

    // Unresolved mise shim NEVER falls through to `opencode upgrade`.
    let unresolved = plan_for_paths(
        Agent::Opencode,
        PathBuf::from("/home/alice/.local/share/mise/shims/opencode"),
        &PlanInputs {
            canonical: Path::new("/usr/bin/mise"),
            mise_which: None,
            mise_tools: &tools,
            ..Default::default()
        },
    );
    assert_eq!(unresolved, Err(SkipReason::UnresolvedMise));
}

#[test]
fn detects_uv_tool_and_standalone_self_updaters() {
    let kimi_uv = plan_for_paths(
        Agent::Kimi,
        PathBuf::from("/home/alice/.local/bin/kimi"),
        &PlanInputs {
            canonical: Path::new("/home/alice/.local/share/uv/tools/kimi-cli/bin/kimi"),
            has_uv: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        kimi_uv.method,
        UpdateMethod::UvTool {
            package: "kimi-cli".into()
        }
    );

    let agy = plan_for_paths(
        Agent::Antigravity,
        PathBuf::from("/home/alice/.local/bin/agy"),
        &PlanInputs {
            canonical: Path::new("/home/alice/.local/bin/agy"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        agy.method,
        UpdateMethod::SelfUpdate {
            program: PathBuf::from("/home/alice/.local/bin/agy"),
            args: vec!["update".into()],
        }
    );

    let opencode = plan_for_paths(
        Agent::Opencode,
        PathBuf::from("/home/alice/.local/bin/opencode"),
        &PlanInputs {
            canonical: Path::new("/home/alice/.local/bin/opencode"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        opencode.method,
        UpdateMethod::SelfUpdate {
            program: PathBuf::from("/home/alice/.local/bin/opencode"),
            args: vec!["upgrade".into()],
        }
    );

    let pi = plan_for_paths(
        Agent::Pi,
        PathBuf::from("/home/alice/.local/bin/pi"),
        &PlanInputs {
            canonical: Path::new("/home/alice/.local/bin/pi"),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        pi.method,
        UpdateMethod::SelfUpdate {
            program: PathBuf::from("/home/alice/.local/bin/pi"),
            args: vec!["update".into(), "--self".into()],
        }
    );

    let unsupported_gemini = plan_for_paths(
        Agent::Gemini,
        PathBuf::from("/usr/local/bin/gemini"),
        &PlanInputs {
            canonical: Path::new("/usr/local/bin/gemini"),
            ..Default::default()
        },
    );
    assert_eq!(unsupported_gemini, Err(SkipReason::Unsupported));
}

#[test]
fn build_update_command_passes_ignore_scripts_for_npm_bun_and_pnpm() {
    let path = OsStr::new("/usr/bin");
    for method in [
        UpdateMethod::Npm {
            package: "@openai/codex".into(),
            prefix: Some(PathBuf::from("/home/alice/.local")),
        },
        UpdateMethod::Bun {
            package: "@openai/codex".into(),
        },
        UpdateMethod::Pnpm {
            package: "@github/copilot".into(),
        },
    ] {
        let cmd = build_update_command(
            &UpdatePlan {
                agent: Agent::Codex,
                binary: PathBuf::from("/home/alice/.local/bin/codex"),
                method,
            },
            path,
        );
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.iter().any(|arg| arg == "--ignore-scripts"),
            "expected --ignore-scripts in {args:?}"
        );
    }
}

#[test]
fn merge_search_paths_prefers_login_path_entries_and_deduplicates() {
    let login =
        std::env::join_paths([PathBuf::from("/nvm/bin"), PathBuf::from("/usr/bin")]).unwrap();
    let process = std::env::join_paths([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).unwrap();
    let merged = merge_search_paths(Some(login.as_os_str()), Some(process.as_os_str()), None);
    let dirs: Vec<PathBuf> = std::env::split_paths(&merged).collect();
    assert_eq!(dirs[0], PathBuf::from("/nvm/bin"));
    assert_eq!(dirs[1], PathBuf::from("/usr/bin"));
    assert_eq!(dirs[2], PathBuf::from("/bin"));
    assert_eq!(
        dirs.iter()
            .filter(|d| d.as_path() == Path::new("/usr/bin"))
            .count(),
        1
    );
}

#[test]
fn parses_mise_ls_json_entries() {
    let raw = br#"{
        "codex": [{
            "version": "0.177.3",
            "requested_version": "latest",
            "install_path": "/tmp/nonexistent-mise/codex/0.177.3",
            "installed": true
        }],
        "github:sst/opencode": [{
            "version": "1.18.35",
            "requested_version": "1.18.35",
            "install_path": "/tmp/nonexistent-mise/opencode/1.18.35",
            "installed": false
        }]
    }"#;
    let tools = parse_mise_ls_json(raw);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].tool, "codex");
    assert_eq!(tools[0].requested_version.as_deref(), Some("latest"));
}

#[test]
fn unix_update_scripts_never_pipe_remote_installers_and_ignore_scripts() {
    for &agent in Agent::ALL {
        let script = unix_update_script(agent).expect("unix update script");
        assert!(
            !script.contains("| sh") && !script.contains("| bash"),
            "agent {} update script must not pipe remote scripts into a shell",
            agent.name()
        );
        assert!(script.contains("bun update --ignore-scripts -g"));
        assert!(script.contains("pnpm add --ignore-scripts -g"));
        assert!(script.contains("npm install --ignore-scripts -g"));
    }
}

#[test]
fn normalizes_version_output_to_bounded_first_line() {
    assert_eq!(
        normalize_version_output(b"\n  codex-cli 0.177.3 \nmore info\n").as_deref(),
        Some("codex-cli 0.177.3")
    );
    assert_eq!(normalize_version_output(b"   \n\t\n"), None);
    let long = "x".repeat(200);
    assert_eq!(
        normalize_version_output(long.as_bytes()).unwrap().len(),
        MAX_VERSION_DISPLAY_CHARS
    );
}

#[cfg(unix)]
#[test]
fn capture_bounded_enforces_deadline_when_successful_parent_leaves_pipe_open() {
    let mut cmd = crate::new_command("/bin/sh");
    cmd.args(["-c", "echo 1.2.3; sleep 2 & exit 0"]);
    let started = Instant::now();
    let result = run_capture_bounded(cmd, Duration::from_millis(200), MAX_VERSION_BYTES);
    assert_eq!(result, None);
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "probe hung past deadline waiting on inherited stdout pipe: {:?}",
        started.elapsed()
    );
}

#[cfg(unix)]
#[test]
fn unix_update_script_resolves_mise_ownership_and_respects_pins() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let shims = home.join(".local/share/mise/shims");
    let cellar_mise_dir = home.join("Cellar/mise/2026.1.0/bin");
    let install_pinned = home.join(".local/share/mise/installs/github-sst-opencode/1.18.35");
    let install_latest = home.join(".local/share/mise/installs/codex/0.177.3/bin");
    let log_file = home.join("actions.log");
    std::fs::create_dir_all(&shims).unwrap();
    std::fs::create_dir_all(&cellar_mise_dir).unwrap();
    std::fs::create_dir_all(&install_pinned).unwrap();
    std::fs::create_dir_all(&install_latest).unwrap();

    // Fake opencode and codex binaries that record if self-update is wrongly called.
    let opencode_bin = install_pinned.join("opencode");
    std::fs::write(
        &opencode_bin,
        format!(
            "#!/bin/sh\necho SELF_OPENCODE:$* >> \"{}\"\n",
            log_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&opencode_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let codex_bin = install_latest.join("codex");
    std::fs::write(
        &codex_bin,
        format!(
            "#!/bin/sh\necho SELF_CODEX:$* >> \"{}\"\n",
            log_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&codex_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Fake Homebrew-installed `mise` binary at `.../Cellar/mise/2026.1.0/bin/mise`.
    let mise_bin = cellar_mise_dir.join("mise");
    let mise_json = format!(
        r#"{{"codex":[{{"version":"0.177.3","requested_version":"latest","install_path":"{}","installed":true}}],"github:sst/opencode":[{{"version":"1.18.35","requested_version":"1.18.35","install_path":"{}","installed":true}}]}}"#,
        home.join(".local/share/mise/installs/codex/0.177.3")
            .display(),
        install_pinned.display()
    );
    std::fs::write(
        &mise_bin,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  which)\n    if [ \"$2\" = \"opencode\" ]; then echo \"{}\"; elif [ \"$2\" = \"codex\" ]; then echo \"{}\"; fi\n    ;;\n  ls)\n    printf '%s\\n' '{}'\n    ;;\n  upgrade)\n    echo \"MISE_UPGRADE:$2\" >> \"{}\"\n    ;;\nesac\n",
            opencode_bin.display(),
            codex_bin.display(),
            mise_json,
            log_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&mise_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Fake `brew` binary that records if `brew upgrade mise` is wrongly called.
    let brew_bin = cellar_mise_dir.join("brew");
    std::fs::write(
        &brew_bin,
        format!("#!/bin/sh\necho BREW:$* >> \"{}\"\n", log_file.display()),
    )
    .unwrap();
    std::fs::set_permissions(&brew_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Expose mock `mise` and `brew` in `$HOME/.local/bin` (which `unix_update_script`
    // prepends ahead of `/opt/homebrew/bin`) so a real Homebrew `mise` on macOS
    // runners never shadows the test fixture, while symlinks still resolve into
    // `Cellar/mise/.../bin/mise`.
    let local_bin = home.join(".local/bin");
    std::fs::create_dir_all(&local_bin).unwrap();
    symlink(&mise_bin, local_bin.join("mise")).unwrap();
    symlink(&brew_bin, local_bin.join("brew")).unwrap();

    // Shims symlink directly to Homebrew's `mise` binary!
    symlink(&mise_bin, shims.join("opencode")).unwrap();
    symlink(&mise_bin, shims.join("codex")).unwrap();

    let path_env = format!("{}:/usr/bin:/bin", cellar_mise_dir.display());

    // 1. Pinned opencode must fail cleanly without running `brew upgrade mise` or `opencode upgrade`.
    let opencode_script = unix_update_script(Agent::Opencode).unwrap();
    let out_pinned = crate::new_command("/bin/sh")
        .arg("-c")
        .arg(&opencode_script)
        .env("HOME", home)
        .env("PATH", &path_env)
        .output()
        .unwrap();
    assert!(
        !out_pinned.status.success(),
        "pinned opencode should not upgrade"
    );
    let stderr = String::from_utf8_lossy(&out_pinned.stderr);
    assert!(
        stderr.contains("Pinned in mise"),
        "expected pin refusal message, got: {stderr}"
    );
    assert!(
        !log_file.exists(),
        "neither brew nor opencode self-update should have run"
    );

    // 2. Unpinned codex shim runs `mise upgrade codex`, never `brew` or `codex update`.
    let codex_script = unix_update_script(Agent::Codex).unwrap();
    let out_latest = crate::new_command("/bin/sh")
        .arg("-c")
        .arg(&codex_script)
        .env("HOME", home)
        .env("PATH", &path_env)
        .output()
        .unwrap();
    assert!(
        out_latest.status.success(),
        "unpinned codex should upgrade via mise; stderr: {}",
        String::from_utf8_lossy(&out_latest.stderr)
    );
    let logged = std::fs::read_to_string(&log_file).unwrap();
    assert_eq!(logged.trim(), "MISE_UPGRADE:codex");
}

#[test]
fn uv_tool_update_replaces_pinned_requirement_with_latest() {
    let plan = UpdatePlan {
        agent: Agent::Kimi,
        binary: PathBuf::from("/home/alice/.local/bin/kimi"),
        method: UpdateMethod::UvTool {
            package: "kimi-cli".to_owned(),
        },
    };
    assert!(
        !plan.method.allows_background_auto_update(),
        "uv tool installs can build sdists and must stay manual-only"
    );
    let cmd = build_update_command(&plan, OsStr::new(""));
    let args: Vec<&str> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
    assert_eq!(args, ["tool", "install", "kimi-cli@latest"]);

    let script = unix_update_script(Agent::Kimi).unwrap();
    assert!(script.contains("uv tool install kimi-cli@latest"));
    assert!(script.contains("exec uv tool install \"${PKG}@latest\""));
    assert!(!script.contains("uv tool upgrade"));
}

#[cfg(unix)]
#[test]
fn run_bounded_command_enforces_deadline_when_grandchild_holds_pipe_open() {
    let mut cmd = crate::new_command("/bin/sh");
    cmd.arg("-c").arg("sleep 30 & exit 0");

    let started = Instant::now();
    let result =
        install::run_bounded_command(cmd, "test-wrapper", Duration::from_millis(200), |_| {});
    let elapsed = started.elapsed();

    assert!(
        matches!(result, Err(Error::InstallTimedOut(_))),
        "expected timeout when grandchild holds pipes open, got: {result:?}"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "run_bounded_command should not wait for grandchild exit; elapsed={elapsed:?}"
    );
}
