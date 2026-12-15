use std::path::PathBuf;

use sheprd_chat_protocol::Agent;

use super::*;

#[test]
fn detects_npm_bun_pnpm_volta_and_claude_self_update() {
    // Standard npm prefix under ~/.local (as installed by Sheprd).
    let plan = plan_for_paths(
        Agent::Codex,
        PathBuf::from("/home/alice/.local/bin/codex"),
        Path::new("/home/alice/.local/lib/node_modules/@openai/codex/bin/codex.js"),
        &[],
        false,
    )
    .unwrap();
    assert_eq!(
        plan.method,
        UpdateMethod::Npm {
            package: "@openai/codex".into(),
            prefix: Some(PathBuf::from("/home/alice/.local")),
        }
    );

    // npm global inside mise's node prefix is updated via npm, NOT `mise upgrade node`.
    let mise_node = MiseTool {
        tool: "node".into(),
        install_path: PathBuf::from("/home/alice/.local/share/mise/installs/node/22.0.0"),
        requested_version: Some("latest".into()),
    };
    let gemini = plan_for_paths(
        Agent::Gemini,
        PathBuf::from("/home/alice/.local/share/mise/installs/node/22.0.0/bin/gemini"),
        Path::new(
            "/home/alice/.local/share/mise/installs/node/22.0.0/lib/node_modules/@google/gemini-cli/dist/index.js",
        ),
        std::slice::from_ref(&mise_node),
        false,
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
        Path::new(
            "/home/alice/.local/share/mise/installs/node/22.0.0/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
        ),
        &[mise_node],
        false,
    )
    .unwrap();
    assert_eq!(
        claude.method,
        UpdateMethod::SelfUpdate {
            program: PathBuf::from("/home/alice/.local/share/mise/installs/node/22.0.0/bin/claude"),
            args: vec!["update".into()],
        }
    );

    // Bun global install.
    let bun_codex = plan_for_paths(
        Agent::Codex,
        PathBuf::from("/home/alice/.bun/bin/codex"),
        Path::new("/home/alice/.bun/install/global/node_modules/@openai/codex/bin/codex.js"),
        &[],
        false,
    )
    .unwrap();
    assert_eq!(
        bun_codex.method,
        UpdateMethod::Bun {
            package: "@openai/codex".into()
        }
    );

    // pnpm global install.
    let pnpm_copilot = plan_for_paths(
        Agent::Copilot,
        PathBuf::from("/home/alice/.local/share/pnpm/copilot"),
        Path::new(
            "/home/alice/.local/share/pnpm/global/5/node_modules/@github/copilot/bin/copilot.js",
        ),
        &[],
        false,
    )
    .unwrap();
    assert_eq!(
        pnpm_copilot.method,
        UpdateMethod::Pnpm {
            package: "@github/copilot".into()
        }
    );

    // Volta install.
    let volta_pi = plan_for_paths(
        Agent::Pi,
        PathBuf::from("/home/alice/.volta/bin/pi"),
        Path::new(
            "/home/alice/.volta/tools/image/packages/@mariozechner/pi-coding-agent/lib/node_modules/@mariozechner/pi-coding-agent/dist/cli.js",
        ),
        &[],
        false,
    )
    .unwrap();
    assert_eq!(
        volta_pi.method,
        UpdateMethod::Volta {
            package: "@mariozechner/pi-coding-agent".into()
        }
    );
}

#[test]
fn detects_homebrew_formula_and_cask() {
    let formula = plan_for_paths(
        Agent::Codex,
        PathBuf::from("/opt/homebrew/bin/codex"),
        Path::new("/opt/homebrew/Cellar/codex/0.177.0/bin/codex"),
        &[],
        false,
    )
    .unwrap();
    assert_eq!(
        formula.method,
        UpdateMethod::HomebrewFormula {
            formula: "codex".into()
        }
    );

    let cask = plan_for_paths(
        Agent::Claude,
        PathBuf::from("/opt/homebrew/bin/claude"),
        Path::new("/opt/homebrew/Caskroom/claude-code/2.1.332/claude"),
        &[],
        false,
    )
    .unwrap();
    assert_eq!(
        cask.method,
        UpdateMethod::HomebrewCask {
            cask: "claude-code".into()
        }
    );
}

#[test]
fn detects_mise_tools_and_respects_pinned_versions() {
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

    let codex = plan_for_paths(
        Agent::Codex,
        PathBuf::from("/home/alice/.local/share/mise/shims/codex"),
        Path::new("/home/alice/.local/share/mise/installs/codex/0.177.3/bin/codex"),
        &tools,
        false,
    )
    .unwrap();
    assert_eq!(
        codex.method,
        UpdateMethod::Mise {
            tool: "codex".into()
        }
    );

    let pinned = plan_for_paths(
        Agent::Opencode,
        PathBuf::from("/home/alice/.local/share/mise/shims/opencode"),
        Path::new("/home/alice/.local/share/mise/installs/github-sst-opencode/1.18.35/opencode"),
        &tools,
        false,
    );
    assert_eq!(
        pinned,
        Err(SkipReason::PinnedInMise {
            tool: "github:sst/opencode".into(),
            version: "1.18.35".into(),
        })
    );
}

#[test]
fn detects_uv_tool_and_standalone_self_updaters() {
    let kimi_uv = plan_for_paths(
        Agent::Kimi,
        PathBuf::from("/home/alice/.local/bin/kimi"),
        Path::new("/home/alice/.local/share/uv/tools/kimi-cli/bin/kimi"),
        &[],
        true,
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
        Path::new("/home/alice/.local/bin/agy"),
        &[],
        false,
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
        Path::new("/home/alice/.local/bin/opencode"),
        &[],
        false,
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
        Path::new("/home/alice/.local/bin/pi"),
        &[],
        false,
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
        Path::new("/usr/local/bin/gemini"),
        &[],
        false,
    );
    assert_eq!(unsupported_gemini, Err(SkipReason::Unsupported));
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
fn unix_update_scripts_never_pipe_remote_installers() {
    for &agent in Agent::ALL {
        let script = unix_update_script(agent).expect("unix update script");
        assert!(
            !script.contains("| sh") && !script.contains("| bash"),
            "agent {} update script must not pipe remote scripts into a shell",
            agent.name()
        );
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
