pub(crate) const HELP: &str = "\
Runs an ACP agent in this terminal and shares the conversation with Sheprd.

Usage:
  sheprd-acp [OPTIONS] AGENT [-- AGENT_ARGS...]
  sheprd-acp [OPTIONS] -- COMMAND [ARGS...]
  sheprd-acp connect ID   Attach stdin and stdout to the running chat ID
                         (Sheprd runs this over SSH for remote chats)
  sheprd-acp multiplex    Carry many chats' connections over stdin and stdout
                         at once (Sheprd runs this over one SSH channel)
  sheprd-acp daemon [serve [--state-dir DIR] [--no-auto-continue] | status [--json] | stop | install-service | uninstall-service | shell-init powershell|bash|zsh|fish]
                        Run or manage the native Sheprd session daemon.
  sheprd-acp [a|attach [TARGET]]
                        Open the interactive fuzzy switcher (or attach directly).
  sheprd-acp ls [--json]
                        List daemon workspaces, shells, and chats.
  sheprd-acp new [sh|AGENT] [--cwd DIR] [--label NAME] [--no-attach] [--json]
                        Create a daemon shell or chat and attach.
  sheprd-acp capture ID [--lines N] [--max-bytes N] [--json]
                        Capture recent scrollback or transcript lines.
  sheprd-acp send ID TEXT [--no-newline] [--json]
                        Send input bytes to a shell or a prompt to a chat.
  sheprd-acp wait ID --until idle|blocked|exit [--timeout SECS] [--json]
                        Wait until a shell or chat reaches the requested state.
  sheprd-acp kill ID [--delete] [--json]
                        Kill a shell or archive/delete a chat.
  sheprd-acp pin ID --policy auto|confirm|shell [--json]
                        Set a shell's post-reboot revival policy.
  sheprd-acp ssh HOST [TARGET]
                        Connect to a remote host's daemon over multiplex v3.
  sheprd-acp display list [--json]
                        List this host's desktop displays and ADB Android devices.
  sheprd-acp display stream --target host[:ID]|android:SERIAL [--width W] [--quality Q] [--fps F]
                        Push SHFM JPEG frames on stdout and read SHCF control on stdin.
  sheprd-acp display frame --target host[:ID]|android:SERIAL [--width W] [--quality Q] [--since HASH]
                        Capture one conditional scaled JPEG frame as JSON.
  sheprd-acp agents [--json]
                         List the agents installed here (one per line, or JSON
                         with cached models, thinking levels, modes, and picks)
  sheprd-acp turns THREAD
                         Show saved turn IDs and dispatch state as JSON, without
                         prompt text or paths. Recovered prompts wait for review.
  sheprd-acp rewind THREAD PROMPT_ENTRY [--files] [--apply]
        Preview a fresh chat quoting messages before a stopped thread's prompt.
        --files also restores its linked checkpoint in the current checkout.
        --apply asks for terminal confirmation and prepares a one-use launch.
  sheprd-acp restore ID   Resume this kept Herdr 2 terminal's exact chat
                         (run at its shell prompt after unexpected loss)
  sheprd-acp session-report AGENT
                        Report bounded session JSON from stdin for HC_TERMINAL_ID.
  sheprd-acp session-install claude|codex|copilot|opencode|pi|omp|letta [--locks]
                        Explicitly install this host's session reporter (Linux/macOS).
  sheprd-acp session-discover TERMINAL AGENT
                        Print the local terminal's verified session binding as JSON.
  sheprd-acp session-convert TERMINAL AGENT
                        Move an idle local agent into a chat; print its endpoint.
  sheprd-acp observe codex|claude SESSION_ID PID START_TICKS [--pane ID]
                        Render the existing Linux agent over stdin/stdout.
                        Starts no agent; input stays in its original terminal.
  sheprd-acp budget THREAD [--json]
                        Show task limits and usage. In chat, use /budget set
                        turns=5 tokens=50000 seconds=600, extend, pause, resume or off.
  sheprd-acp pty-holder --id ID [--state-dir DIR] [--socket PATH]
                        [--scrollback-dir DIR] [--cwd DIR] [--cols N] [--rows N]
                        [--boot-id ID] [--env KEY=VAL]... [-- COMMAND [ARGS...]]
                        Run a detached PTY holder owning one shell and its
                        rotating disk scrollback ring-log.
  sheprd-acp pod [status | groups | plan PATH [SYMBOL] | staged] [--json]
                        Enable Virtual pods in Settings → Labs first.
                        List automatic pods or recent activity across hosts,
                        announce an edit or check staged paths for overlap.
  sheprd-acp pod exchange
                        Desktop discovery protocol on stdin/stdout.
  sheprd-acp traces index [--json]
                        Index this host's Claude Code, Codex, Pi and omp sessions,
                        reading only what changed; secrets are redacted.
  sheprd-acp traces watch [--json]
                        Index, then keep indexing as agents write; print each
                        changed session (JSON lines with --json) until stopped.
  sheprd-acp traces list [--agent AGENT] [--limit N] [--json]
                        The most recently updated indexed sessions.
  sheprd-acp traces overlap [--days N] [--agent NAME] [--host ID] [--at UNIX_MS] [--json]
                        Recent count and daily peaks, or active sessions at an instant.
  sheprd-acp traces activity [--days N] [--json]
                        Sessions and messages per day and agent.
  sheprd-acp traces usage [--range 24h|7d|30d|90d] [--host ID] [--card FILE]
                         [--design classic|receipt|story|grid] [--json]
                        Tokens and estimated API cost by agent, model, machine,
                        and project, with the previous range for comparison;
                        --card writes the cost card as a PNG in --design's look.
  sheprd-acp traces credit [--days N] [--factors] [--json]
                        What the credit ledger kept: each plan limit window's
                        reads and each chat prompt's model and thinking level;
                        --factors prints what each model and thinking level
                        costs in plan credit, learned from the last 14 days.
  sheprd-acp traces habits [--range 7d|30d|90d|365d] [--host ID] [--card FILE]
                         [--design classic|receipt|story|grid] [--json]
                        Your prompts, estimated hours, streaks, and the app's
                        own counts, from every session the index holds; --card
                        writes the share card as a PNG in --design's look.
  sheprd-acp traces peers [--json]
                        Last acknowledged replication progress for each host route.
  sheprd-acp traces exchange
                        One bounded replication request on stdin and reply on stdout;
                        used by connected Sheprd hosts over authenticated transport.
  sheprd-acp library export [--after N] [--replica ID]
                        One page of what this host's chats sent, as JSON; used by
                        connected Sheprd hosts over authenticated transport.
  sheprd-acp library fetch ITEM
                        Write an item's kept copy to stdout.
  sheprd-acp library purge --before UNIX_MS [--dry-run]
                        Remove the kept copies of what was sent before a time,
                        or count them; their captions and thumbnails stay.
  sheprd-acp mcp-gateway [AGENT]
                        Forward MCP requests to this host’s gateway.
  sheprd-acp thread-mcp --thread ID
                        Serve thread ID's conversation to its agent over MCP
                        on stdin/stdout, read-only (chats start it themselves).
  sheprd-acp bot-mcp --bot SLUG [--root DIR]
                        Serve coordinator bot SLUG's home and work store over
                        MCP on stdin/stdout (uses SHEPRD_BOTS_ROOT if set).
  sheprd-acp bot-preamble --bot SLUG [--root DIR] [--first-run]
                        Print coordinator bot SLUG's system preamble to stdout.
  sheprd-acp steer-pop [--format antigravity|claude|copilot|gemini|plain] [--endpoint ID] [--session-id ID]
                        Pop pending steered prompts from SHEPRD_CHAT_ENDPOINT
                        for the active agent session and print hook output.
  sheprd-acp steer-install [--uninstall] antigravity|claude|copilot|gemini
                        Explicitly install (or remove) this host's hook for
                        mid-turn steering without cancelling the running turn.
  sheprd-acp mirror codex|claude FILE [--pane ID] [--endpoint ID]
                        Watch an existing JSONL transcript, read-only; starts
                        no agent and changes no Herdr pane metadata. Prints
                        its endpoint ID once ready. Stop with Ctrl+C.
  sheprd-acp t3 THREAD|--new --token-file FILE [--server URL] [--pane ID]
                [--endpoint ID]
                        Follow a T3 Code thread live and pass on its chat's
                        prompts, answers, stops, and model changes, with the
                        token `sheprd-t3 pair` kept in FILE; starts no agent.
                        Prints its endpoint ID once ready. Stop with Ctrl+C.
                        With --new, first start a thread in a checkout, as
                        `sheprd-t3 new` does: [--cwd PATH] [--prompt TEXT]
                        [--title TEXT] [--provider ID] [--model SLUG]
                        [--mode MODE] [--plan] [--base REF [--branch NAME]].

Agents:
  antigravity agy acp
  claude     claude itself, or with --acp claude-agent-acp
             (or npx @agentclientprotocol/claude-agent-acp)
  codex      codex app-server, or with --acp codex-acp
             (or npx @agentclientprotocol/codex-acp)
  copilot    copilot --acp
  gemini     gemini --acp
  kimi       kimi acp
  muse       muse acp
  opencode   opencode acp
  pi         pi-family --mode rpc: the one SHEPRD_PI_PROGRAM names
             (Sheprd's Settings > Chat > Pi program picks it, default
             pi), else the first of pi, pi-bolt, pig installed; with
             --acp pi-acp (or npx pi-acp)

Options:
  --acp          Use the agent's ACP adapter, not the agent itself
                 (also HERDR_ACP_ADAPTER=1)
  --choose       Let clients switch to another installed agent whenever
                 the agent is idle (default for built-in agents; Ctrl+O here)
  --cwd DIR      Run the session in DIR instead of the current directory
  --load ID      Continue the agent's session ID instead of starting a new one
  --resume ID    Continue session ID, and stop rather than start a new one
                 when the agent cannot (Sheprd restores chats with it)
  --continuation ID  Start from a private one-use context prepared by Sheprd
  --thread ID    Keep the continued session in thread ID, its transcript
                 and agents, rather than a new thread
  --name NAME    The name to show for a custom command
  --mcp-server JSON
                 Also give the agent this stdio MCP server, as ACP's
                 McpServerStdio: {\"name\": NAME, \"command\": PATH,
                 \"args\": [..], \"env\": [{\"name\": VAR, \"value\": TEXT}]}.
                 Repeatable; ACP agents get it in their sessions, Claude
                 and Codex on their command lines, Pi not at all
  --brief-file FILE
                 Send FILE's text as the first prompt, marked as another
                 agent's brief, then remove FILE (sheprd chat new --prompt)
  --muted-brief-file FILE
                 Like --brief-file, with push alerts off for this chat
  --brief-from AGENT
                 The agent that wrote the brief
  --find-file FILE
                 Look for what a search in FILE did not find, then remove
                 FILE; the chat ends by itself after 30 idle minutes
  --headless     Draw nothing; clients such as Sheprd drive the session
  --no-attach    Do not listen for Sheprd
  -h, --help     Show this help
  -V, --version  Show the version

Idle chats on Linux:
  SHEPRD_CHAT_HIBERNATE_MINUTES sets the idle time before a saved native
  Claude or Codex agent sleeps (default 30, 0 disables). A prompt wakes it.

Keys:
  Enter          Send the prompt, or queue it while the agent works
  Alt+Enter      New line
  Esc            Cancel the running turn
  /              Complete the agent's commands: Tab takes one, Up/Down choose
  Up/Down        Recall earlier prompts from an empty prompt
  Shift+Tab      Next session mode
  Ctrl+O         Settings: agent (built-in agents), model, thinking level,
                 mode (Left/Right change)
  PgUp/PgDn, mouse wheel  Scroll the transcript
  Ctrl+D         Quit when the prompt is empty
";
