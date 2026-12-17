# Plan: `sheprd-acp` native session daemon (`sheprd-daemon`)

A first-class, Sheprd-owned session backend built into the existing `sheprd-acp`
binary, backed by a new shared crate `crates/sheprd-daemon`. It unifies
workspaces, tab/split layouts, durable agent chats, and persistent interactive
shells under one host daemon—giving users a zero-upstream-dependency alternative
to Herdr, T3 Code, and tmux while keeping all existing backends and standalone
`sheprd-acp` workflows 100% compatible.

Read `AGENTS.md` and `docs/engineering-guide.md` first; all workspace lints
(`unsafe_code = "deny"`, `clippy::unwrap_used = "deny"`,
`clippy::expect_used = "deny"`) and the 1,000-line file limit apply throughout.

## Design goals

1. **Optional native backend, zero breakage.** Adds `TerminalBackend::Sheprd`
   and `WorktreeBackend::SHEPRD` beside Herdr 1, `herdr-core`, `tmux`, and T3.
   Existing `sheprd-acp` commands (`connect`, `multiplex` v1/v2, `restore`,
   `t3`, `mirror`, `observe`, `traces`, `library`, `session-*`, `steer-*`,
   `display`, and standalone in-pane chats) continue to work unchanged.
2. **Survive daemon kills, crashes, and upgrades without dropping a shell or
   mid-turn agent.** Process separation between the killable brain/store daemon
   and detached PTY/chat holders guarantees zero live disruption on daemon
   restart.
3. **Survive full OS reboots "like nothing happened."** Durable SQLite WAL
   state + rotating raw-byte scrollback logs + eager boot revival restore
   workspaces, layouts, scrollback, `cwd`, and running chats—including
   automatically continuing agents that were mid-turn when the host rebooted.
4. **Plain SSH and terminal users are first-class citizens.** Single-binary
   deployment (`sheprd-acp`), auto-start on demand, fast fuzzy switcher TUI,
   raw PTY passthrough with minimal prefix chords, and resilient `sheprd-acp
   ssh <host>` over `multiplex` v3.
5. **Unix first, Windows quickly.** Shared framing, `private_endpoint`
   transport (Unix sockets + Windows named pipes), and a narrow `PtyHost`
   abstraction so Windows ConPTY slots in immediately after Unix `openpty`.

## Process topology

All roles ship inside the single `sheprd-acp` binary:

```text
Clients (simultaneous, equal):
  • Sheprd GPUI (`TerminalBackend::Sheprd`, local / SSH / relay)
  • Plain SSH / Terminal (`sheprd-acp a`, `ls`, `new`, `ssh`)
  • Mobile (`sheprd-remote-control`) & CLI scripts / automations
                        │
                        │ private_endpoint / `sheprd-acp multiplex` (v3)
                        ▼
  ┌──────────────────────────────────────────────────────────┐
  │ `sheprd-acp daemon` (Brain · SQLite WAL · Multiplexer)   │
  │  • state.db: workspaces, tabs, terminals, chats, receipts│
  │  • Stream 0: Control RPC + sequenced state event stream  │
  │  • Streams 1..N: Attached chat & PTY streams             │
  │  • Killable & hot-upgradeable at any time                │
  └──────────────┬─────────────────────────────┬─────────────┘
                 │ local sockets/pipes         │ local sockets/pipes
   ┌─────────────▼─────────────┐  ┌────────────▼──────────────┐
   │ Detached PTY Holders      │  │ Detached Chat Workers     │
   │ (`sheprd-acp pty-holder`) │  │ (`sheprd-acp` worker)     │
   │ • 1 tiny proc per shell   │  │ • 1 proc per live chat    │
   │ • detached setsid / job   │  │ • detached setsid / job   │
   │ • owns PTY + ring-log     │  │ • owns agent child proc   │
   │ • OSC 7/2/133/7577 scan   │  │ • appends thread journal  │
   │ • survives daemon restart │  │ • survives daemon restart │
   └───────────────────────────┘  └───────────────────────────┘
```

### State directory layout

Under the user's private state directory (`$XDG_STATE_HOME/sheprd/daemon` on
Unix, `%LOCALAPPDATA%\sheprd\daemon` on Windows; `0700` on Unix):

- `state.db` (+ `-wal` / `-shm`): SQLite WAL database (`PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;`).
- `daemon.sock` (Unix) / `\\.\pipe\sheprd-daemon` (Windows): host control socket.
- `daemon.lock` + `daemon.json`: single-instance lock, PID, version, boot ID.
- `ptys/<terminal_id>.sock` (Unix) / `\\.\pipe\sheprd-pty-<id>` (Windows): detached PTY holder endpoints.
- `scrollback/<terminal_id>/{a.log,b.log}`: bounded 2 × 4 MiB rotating raw-byte ring logs.
- Chat endpoints and threads reuse `sheprd_chat_protocol`'s existing private endpoint and `threads/` directories.

## Crate architecture: `crates/sheprd-daemon`

No GPUI and no Tokio runtime. Blocking I/O on caller-owned worker threads,
matching `sheprd-core-client` and `sheprd-chat-protocol`.

Dependencies (all already in workspace `Cargo.toml`):
- `sheprd-backend`, `sheprd-chat-protocol`, `sheprd-client`, `sheprd-session`,
  `sheprd-terminal`
- `rusqlite` (bundled), `serde`, `serde_json`, `thiserror`, `uuid`,
  `crossbeam-channel`
- Platform boot-id lookup: `std::fs` (Linux), `libc`/`sysctl` or `Command`
  (macOS), `windows-registry` (Windows)

### Modules in `crates/sheprd-daemon`

1. `boot`: `BootId` newtype + `current_boot_id() -> Result<BootId>`
   - Linux: `/proc/sys/kernel/random/boot_id`
   - macOS: `kern.bootsessionuuid` (via `sysctl -n kern.bootsessionuuid`, cached once per process)
   - Windows: UUID stored in `HKCU\Volatile Environment\SHEPRD_BOOT_ID` (created if missing; OS clears volatile environment on reboot/logoff)
2. `protocol`: Stream `0` length-prefixed JSON wire (`VERSION = 1`, `REVISION = 1`), reusing `sheprd_chat_protocol::frame` bounds (16 MiB max frame):
   - `Hello { client, version, revision, after_seq: Option<u64> }`
   - `Request { id: CommandId, op: Op }`
   - `Op`:
     - `Ping`, `Info` (version, boot_id, host stats, shutdown/revival status)
     - `ListState` (full snapshot at `seq`)
     - `EditSpaces { edits: Vec<sheprd_session::spaces::Edit> }`
     - `SpawnTerminal { workspace_id, cwd, argv, env, cols, rows, boot_policy, label }`
     - `KillTerminal { id }`, `ResizeTerminal { id, cols, rows }`, `UpdateTerminalMeta { id, boot_policy, label }`
     - `CreateChat { workspace_id, cwd, agent, model, mode, auto_accept, prompt, title }`
     - `WakeChat { thread_id }`, `ArchiveChat { thread_id }`, `DeleteChat { thread_id }`, `SetChatAutoContinue { thread_id, enabled }`
     - `CaptureTerminal { id, max_bytes }`, `SendTerminalInput { id, bytes }`
     - `DrainAndReload` (graceful daemon upgrade handoff)
   - `Reply { id: CommandId, seq: u64, result: Result<ReplyBody, RpcError> }`
   - `Event { seq: u64, kind: EventKind }` — ordered stream with no gap after `ListState`:
     - `SpacesUpdated { version, spaces }`
     - `TerminalUpserted(TerminalRecord)`, `TerminalRemoved { id }`
     - `ChatUpserted(ChatRecord)`, `ChatRemoved { thread_id }`
     - `RevivalProgress { total, completed, failed }`
3. `holder_protocol`: Binary/length-prefixed framing between `daemon` ↔ `pty-holder` (over `private_endpoint`):
   - `HolderHello { terminal_id, boot_id, pid, cols, rows, cwd, ring_seq }`
   - `HolderToDaemon`: `Output { seq, bytes }`, `Meta(TerminalMetaUpdate)` (cwd, title, osc7577, osc133, fg_process), `Exited { code, signal }`, `ScrollbackChunk { offset, bytes, eof }`
   - `DaemonToHolder`: `Input { bytes }`, `Resize { cols, rows, pixel_w, pixel_h }`, `ReadScrollback { max_bytes }`, `Signal { sig }`, `Shutdown { preserve_shell: bool }`
4. `store`: SQLite WAL persistence (`Store::open(path)` + `Store::open_in_memory()` for tests):
   - Schema versioned via `PRAGMA user_version`.
   - Tables:
     - `meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)` — `boot_id`, `last_shutdown_kind`, `last_shutdown_at`, `spaces_version`, `spaces_json`
     - `terminals(id TEXT PRIMARY KEY, workspace_id TEXT, label TEXT, cwd TEXT NOT NULL, argv_json TEXT NOT NULL, env_json TEXT NOT NULL, cols INTEGER NOT NULL, rows INTEGER NOT NULL, title TEXT, osc7577_json TEXT, boot_policy TEXT NOT NULL, run_state TEXT NOT NULL, last_boot_id TEXT, holder_pid INTEGER, exit_code INTEGER, updated_at INTEGER NOT NULL, closed INTEGER NOT NULL DEFAULT 0)`
     - `chats(thread_id TEXT PRIMARY KEY, endpoint_id TEXT NOT NULL, workspace_id TEXT, cwd TEXT NOT NULL, agent TEXT NOT NULL, adapter INTEGER NOT NULL, session_id TEXT, title TEXT, run_state TEXT NOT NULL, blocked_reason TEXT, last_tool TEXT, auto_continue INTEGER NOT NULL DEFAULT 1, auto_resume_turn_id TEXT, auto_resume_count INTEGER NOT NULL DEFAULT 0, queued_prompts_json TEXT NOT NULL DEFAULT '[]', last_boot_id TEXT, worker_pid INTEGER, archived INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL)`
     - `command_receipts(command_id TEXT PRIMARY KEY, seq INTEGER NOT NULL, reply_json TEXT NOT NULL, created_at INTEGER NOT NULL)` — bounded retention (last 2,048 receipts), providing T3-style strict idempotency across reconnects.
5. `scrollback`: Bounded rotating raw-byte ring-log (`RingLog`, 2 × 4 MiB segments) + `sanitize_replay(&[u8]) -> Vec<u8>` (strips DA1/DA2/CPR/OSC 10-11 queries and appends alt-screen exit + SGR reset so history from crashed fullscreen apps never corrupts a restored terminal).
6. `client`: Blocking daemon client + `SheprdBackend` implementing `sheprd_backend::{Backend, WatchBackend, Terminal}` (wired in PR 6).

## Eager boot revival & automatic "keep going" continuation

On daemon startup:

1. Read `current_boot_id()` and compare with each non-closed terminal and
   non-archived chat's `last_boot_id`.
2. **Same `boot_id` (daemon crash / `kill -9` / upgrade):**
   - Probe every recorded `pty-holder` and `chat-worker` socket.
   - Reattach to every live holder/worker with **zero disruption** to running
     shells or in-flight agent turns.
   - Dead workers on the same boot are marked crashed and revived (bounded to 1
     automatic retry per turn).
3. **Different `boot_id` (OS reboot):**
   - **Eager shell revival** (concurrency cap: 6 at a time to avoid boot I/O
     thrashing):
     - Spawn a detached `pty-holder` for every non-closed terminal, attaching
       its existing `scrollback/<id>/` ring-log so history is immediately
       available.
     - Restore command selection:
       1. Valid signed OSC 7577 resume report → launch that command in saved `cwd`.
       2. `boot_policy == AutoRestart` (pinned dev server/watcher) → launch recorded `argv` in saved `cwd`.
       3. `boot_policy == Confirm` → open shell in saved `cwd` and print a hint banner naming the previous command.
       4. Default (`Shell`) → open login shell in saved `cwd` with saved scrollback above a dim restore divider (`── restored after reboot · <cwd> ──`).
   - **Eager chat revival + automatic continuation:**
     - All active chats load their durable thread state and appear immediately.
     - Chats with `run_state == Working` or non-empty `queued_prompts_json` at
       shutdown enter the **Auto-Continue queue**:
       1. **Network readiness gate**: wait (exponential backoff, max 60s) for
          outbound network/DNS readiness before launching agents after a reboot
          so Wi-Fi bring-up doesn't cause immediate turn failures.
       2. **Safety rails**:
          - **`blocked` chats NEVER auto-continue**: if the agent was waiting
            on a permission approval or user question before reboot, resume the
            session as `idle` with an explicit notice (*"Interrupted while
            waiting for your approval before reboot"*) and surface the badge.
          - **Loop breaker**: `auto_resume_count` is capped at **1** per
            `auto_resume_turn_id` (reset only when the user sends a new
            prompt). Prevents an OOM/kernel-panic command from boot-looping.
          - **Opt-out**: global `[daemon] auto_continue_on_reboot = true` plus
            per-chat `auto_continue` flag.
       3. **Resume + attributed continuation prompt**:
          - Launch worker with `--resume <session_id> --thread <thread_id>`
            (falling back to `sheprd_chat_protocol::handoff` if native resume
            fails).
          - Emit a distinct `EntryKind::Handoff`-style / `RebootContinue`
            divider and send a fenced system continuation block informing the
            agent:
            - shutdown kind (`graceful shutdown` vs `unexpected power loss`)
            - last active tool call (if recorded on `SIGTERM` / tool start)
            - restored `cwd`
            - explicit note that pre-reboot background shells, dev servers, and
              sub-processes are gone and working tree state may be partial, so
              inspect `git status` / files before continuing the user's task.
          - Preserve any previously queued user prompts in order behind it.

## `multiplex` v3 compatibility

- Existing `SHEPRD_CHAT_MUX_VERSION` negotiation in `crates/sheprd-acp/src/multiplex.rs`:
  - v1 / v2: unchanged, opens chat endpoint streams directly.
  - v3: reserves stream `0` for `sheprd_daemon::protocol` (control RPC + event stream) and prefixes new stream opens with a 1-byte kind tag (`0x01` = chat `EndpointId`, `0x02` = terminal `TerminalId`).

## First-class terminal & plain SSH UX

All terminal commands auto-start `sheprd-acp daemon` if not running:

- `sheprd-acp` / `sheprd-acp a [TARGET]` — fast fuzzy switcher TUI
  (`nucleo-matcher` + `ratatui`), grouped by workspace with git branch, live
  status (`● working`, `◆ approval`, `↻ resuming`, `○ idle`, `$_ shell`), and a
  live preview pane.
- `sheprd-acp new [sh | claude | codex | ...]` — creates a shell or chat in the
  workspace matching `$PWD` and attaches.
- `sheprd-acp ls [--json]`, `capture <id>`, `send <id> <text>`, `wait <id>
  --until idle|blocked|exit`, `kill <id>`, `pin <id> --policy auto|confirm|shell`.
- `sheprd-acp ssh <host>` — connects via `ssh <host> sheprd-acp multiplex` (v3)
  with automatic reconnect + sequence-cursor catch-up for plain-terminal users.
- Inside an attached session:
  - **Shell**: raw PTY passthrough (truecolor, kitty graphics, OSC 52, mouse).
  - **Chat**: existing rich chat TUI (`crates/sheprd-acp/src/tui.rs`).
  - **Minimal prefix** (default `Ctrl+Space`, configurable): `s` fuzzy switcher,
    `d` detach, `c` new session, `n`/`p` cycle workspace sessions, `[` local
    scrollback/copy mode, `f` claim driving viewport size.

## PR breakdown & orchestration waves

| PR | Branch | Scope | Depends on |
| --- | --- | --- | --- |
| **PR 1** | `feat/sheprd-daemon-pr1-crate` | New crate `crates/sheprd-daemon`: `boot`, `protocol`, `holder_protocol`, `store` (SQLite WAL + receipts), `scrollback` (`RingLog` + `sanitize_replay`), workspace `Cargo.toml`, `docs/crate-map.md`, unit tests | `main` |
| **PR 2** | `feat/sheprd-daemon-pr2-core` | `sheprd-acp daemon`, `multiplex` v3 (v1/v2 compatible), detached chat worker supervision, `SIGTERM` graceful stamping, eager boot revival with network wait + loop-breaker + automatic `RebootContinue` prompt, service install (`systemd`/`launchd`) | PR 1 |
| **PR 3** | `feat/sheprd-daemon-pr3-pty` | `PtyHost` trait + Unix `openpty`/`setsid` detached `sheprd-acp pty-holder`, rotating disk ring-log, OSC 7/2/133/7577 scanner integration, live `cwd` tracking, daemon crash/upgrade reattach, eager boot shell revival + integration tests | PR 1 (+ integrates cleanly with PR 2) |
| **PR 4** | `feat/sheprd-daemon-pr4-tui` | First-class terminal & SSH UX: `sheprd-acp a` fuzzy switcher (`nucleo-matcher`), raw shell passthrough + prefix chords, seamless chat/shell switching, `ls`/`new`/`capture`/`send`/`wait`/`ssh` CLI commands + docs | PR 1, PR 2, PR 3 |
| **PR 5** | `feat/sheprd-daemon-pr5-windows` | Windows `PtyHost` via ConPTY (`CreatePseudoConsole` + `CREATE_NEW_PROCESS_GROUP \| DETACHED_PROCESS \| CREATE_BREAKAWAY_FROM_JOB`), named-pipe holders, `HKCU\Volatile Environment` boot ID, Windows logon service registration + CI checks | PR 3 |
| **PR 6** | `feat/sheprd-daemon-pr6-backend` | `TerminalBackend::Sheprd` & `WorktreeBackend::SHEPRD`, `SheprdBackend` (`Backend` + `WatchBackend` + `Terminal`) in `sheprd-daemon`, wiring into `sheprd-gpui`, `sheprd-remote-control`, `sheprd-notify`, and `sheprd` CLI | PR 1, PR 2, PR 3 |

## Verification & bounds

- Every crate and module obeys `unsafe_code = "deny"`, `clippy::unwrap_used = "deny"`, `clippy::expect_used = "deny"`, and `just check-file-size` (<= 1,000 lines/file).
- Bounded resources: 8 MiB max scrollback per terminal (2 × 4 MiB), 16 MiB max wire frame, 2,048 max command receipts, 6 concurrent boot spawns, max 1 automatic reboot continuation per interrupted user turn.
- Headless unit & integration tests per PR; daemon-kill reattach test and simulated reboot (`boot_id` change) recovery test required in PR 2 and PR 3.
