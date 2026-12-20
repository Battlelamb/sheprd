# Plan: Sheprd as an MCP server

Any MCP client (Claude Desktop, Claude Code, Codex, Cursor, Zed, and so on)
can use what only Sheprd shows or keeps: its windows and tabs, browser pages
and the user's notes on them, worktrees, pull request and CI status,
repository memory, checkpoints, ports, usage, and events. Today agents reach
this through the `sheprd` CLI (`docs/cli.md`) and the managed skill, and only
agents that can run shell commands and have loaded the skill use it. Read
`AGENTS.md` first; its rules apply throughout.

## Decisions

| Question | Decision |
| --- | --- |
| Gate | Both. A Cargo feature `mcp` on `sheprd-gpui`, in its `default` set so release builds include it, and a runtime switch `[features] mcp = false`, shown in Settings > General. A build without the Cargo feature has no MCP code, subcommand, or Settings row. |
| Default | Off. With the switch off, `sheprd mcp` still starts and answers `initialize`, but lists no tools and refuses every call. Its `instructions` say how to turn it on. |
| Transport | stdio only. The client starts `sheprd mcp`, which runs without GPUI, as every other `sheprd` command does, and turns each tool call into the control-socket request the matching CLI command sends. There is no new listener, port, token, or runtime. Streamable HTTP is out of scope (see Later). |
| Tools | A curated set with typed input schemas (below), not every CLI command. Each acts as its CLI command does: checkpoint restore, worktree create, fan-out, and teleport open the app's own dialog for the user to confirm; memory, notes, checkpoints taken, pages, and port forwards change at once. |
| Runtime | Blocking threads, no Tokio (`AGENTS.md`: no runtime around the blocking socket worker). MCP over stdio is newline-delimited JSON-RPC, which takes very little code to write by hand, so we add no `rmcp` (it requires Tokio). |

## Shape

```text
MCP client ──stdio──► sheprd mcp ──control socket──► running Sheprd app
                       │  (no GPUI)                    (existing handlers,
                       │                                dialogs, bounds)
                       └─ answers "no app needed" tools itself
                          (memory get, checkpoint list, ...)
```

### `crates/sheprd-mcp` (new, no GPUI, no runtime)

A sans-transport MCP server core, separate from Sheprd's own tools. It
justifies a crate because `sheprd-acp` will need the same core for the
servers `docs/memory-plan.md` (`sheprd-acp memory-mcp`) and
`docs/threads-plan.md` (`sheprd-acp thread-mcp`) plan, and `sheprd-acp`
cannot depend on `sheprd-gpui`.

- `jsonrpc`: request, notification, response, and error types; strict
  decoding. A batch (a JSON array) is refused, as MCP 2025-06-18 and later
  no longer allow batches.
- `protocol`: `initialize` with version negotiation (accept `2025-11-25`,
  `2025-06-18`, and `2025-03-26`, whose clients ignore the fields later
  revisions added; echo the client's version when supported, else the
  latest),
  `ping`, `tools/list`, `tools/call`, `notifications/initialized`, and
  `notifications/cancelled`. `serverInfo` gives `sheprd` and
  `sheprd_updater::APP_VERSION`.
- `tool`: `Tool { name, title, description, input_schema, annotations }` and
  `ToolResult { content, structured_content, is_error }`. Annotations carry
  `readOnlyHint`, `destructiveHint`, `idempotentHint`, and `openWorldHint`.
- `serve(info, input: impl BufRead + Send, output: impl Write + Send, handler: impl Handler)`,
  where `Handler` gives the tools, answers calls, and may give
  `instructions`. It is a trait because each server (`sheprd mcp`, the
  planned `sheprd-acp` ones, the tests) supplies all three together:
  - A reader thread reads stdin lines, refusing a line over
    `MAX_MESSAGE` (match the control protocol's 256 KiB) without buffering
    more of it. It answers `ping` itself, so a long call does not stall
    pings. It forwards `tools/call` to one worker through a bounded channel.
  - One call runs at a time, in arrival order, which keeps the control
    socket's single request in flight. A `notifications/cancelled` for the
    running call drops its reply, as the spec requires. The call is not
    aborted: control-socket waits are already capped by
    `MAX_WAIT_SECONDS`.
  - Output is written one line per message, and stdout is never used for
    anything else. Diagnostics go to stderr.
- `Error` and `Result` (`thiserror`), with variants for I/O, oversize,
  malformed JSON, and protocol misuse. A tool's own failure is not a
  protocol error: it is a `ToolResult` with `is_error: true`.

### `sheprd mcp` in `sheprd-gpui` (`#[cfg(feature = "mcp")]`)

- `cli/control/mcp.rs` parses `sheprd mcp [serve]` and
  `sheprd mcp config [--client claude|claude-code|codex|cursor]`. The second
  prints the snippet to paste into the client's configuration, with the
  absolute executable path (`agent_skill::executable()`), since a macOS
  bundle puts nothing on `PATH`.
- `control/client.rs`: split `run` into `dispatch(command, &Context) ->
  Result<Output>` and `finish`, so MCP reuses every family's existing code
  path without printing. `Output`'s JSON data becomes `structuredContent`
  and its text becomes the `text` content.
- `mcp/tools.rs`: one `macro_rules!` table between `keep-sorted` markers.
  Each row declares the tool name, a Fluent-free English description (agents
  read these, and they are protocol text, not UI), annotations, the input
  schema as `serde_json::json!`, and a parser from arguments to a typed
  `ControlCommand`. Unknown or ill-typed arguments return `is_error`. A
  string is never dispatched on directly.
- Every tool takes an optional `window` argument, matching the CLI's
  `--window` contract. The caller comes from the environment, as in the CLI
  (`HERDR_PANE_ID`, `HERDR_WORKSPACE_ID`, `HC_TERMINAL_ID`): an agent in a
  Herdr pane acts in its own window, and one outside Herdr acts in the
  frontmost one. Targeting refuses rather than acting in another session's
  window, just as it does today.
- An error maps to `is_error` content that holds the CLI's exit-code name
  (`control::client::code`), so clients can tell "app not running" from
  "refused" from "not found".

### The gate

- `config/features.rs`: add `mcp: Mcp = false, "features-mcp",
  "features-mcp-description"`. Extend the `features!` macro so an entry
  carries `#[cfg(feature = "mcp")]` onto its field, variant, and match arms.
  Without the Cargo feature, the row, key, and messages disappear, and an
  `mcp = true` left in a config file is ignored like any unknown key.
- Messages go in a new `crates/sheprd-gpui/locales/en-US/mcp.ftl`, so other
  branches don't edit the same file.
- Protocol: add `Caller.via: Option<Via>` with
  `Via::Mcp { client: String }`, where `client` is the `clientInfo.name`
  from `initialize`, printable and at most 64 bytes. It is skipped on the
  wire when absent, and `PROTOCOL_VERSION` goes up to 16. An older app
  refuses the field (`deny_unknown_fields`), so MCP fails closed against it.
- The app's control server (`control/server.rs`) refuses any request with
  `via: Some(Mcp)` while `[features] mcp` is off. The app is the authority.
  A dialog an MCP call opens names the client ("Requested by Cursor via
  MCP").
- `sheprd mcp` reads `[features] mcp` from the config file at each
  `tools/list` and `tools/call`. This is a bounded read in a separate
  process, never the UI thread. Tools that need no app (memory get,
  checkpoint list, cloud list) cannot rely on the app's refusal, so this
  read is what gates them.

## Tools (v1)

Read-only (`readOnlyHint: true`):

| Tool | CLI equivalent |
| --- | --- |
| `status` | `status` |
| `window_list` | `window list` |
| `window_alerts` | `window alerts` |
| `tab_list` | `tab list` |
| `browser_list`, `browser_text` | `browser list`, `browser text ID` |
| `browser_feedback` | `feedback --wait S` (bounded wait) |
| `worktree_list` | `worktree list` |
| `chat_status` | `chat status` |
| `notes_get`, `notes_list` | `notes get`, `notes list` |
| `memory_index`, `memory_list`, `memory_search`, `memory_get` | `memory index\|list\|search\|get` |
| `checkpoint_list`, `checkpoint_diff` | `checkpoint list\|diff` |
| `pr_status`, `pr_checks`, `pr_comments` | `pr status\|checks\|comments` |
| `ports_list` | `ports list` |
| `usage`, `system` | `usage`, `system` |
| `security_list` | `security` |
| `events_wait` | `wait …` (bounded) |

Acting (no change without the user's say where the CLI asks today):

| Tool | CLI equivalent | Notes |
| --- | --- | --- |
| `browser_open` | `browser open` | URL or absolute file; `placement` tab or beside |
| `browser_navigate`, `browser_reload` | `browser navigate\|reload` | |
| `chat_push` | `chat push [on\|off] --pane ID` | Give `pane` from `chat_status` and `enabled` as a boolean. Omit `enabled` to inspect `inbox.push_enabled`. Changes require desktop confirmation within one minute. |
| `code_open` | `code open FILE[:LINE]` | read-only tab |
| `notes_set` | `notes set` | the caller's checkout |
| `memory_add`, `memory_pin`, `memory_forget` | `memory add\|pin\|forget` | refuses secrets as the CLI does; `memory_forget` has `destructiveHint` |
| `checkpoint_create` | `checkpoint create` | |
| `checkpoint_restore` | `checkpoint restore` | opens the dialog |
| `ports_open`, `ports_forward` | `ports open\|forward` | |
| `worktree_create`, `fan_out`, `teleport` | same | open the app's dialog prefilled; the user confirms |

Left out of v1: `app quit`, `run COMMAND` (any palette command), `ports
stop|pause`, `cloud exec`, `config`/`theme`/`font`/`keybinds` writes,
`remote` pairing, `update`, `mod`, and `automation approve`. They are
either too broad for an unattended client or already exist in Herdr's own
CLI.

## Settings

The `[features] mcp` switch in Settings > General is the entry, with a
description saying what it allows and pointing to `sheprd mcp config`. When
the switch is on, a "Copy client configuration" button under the row puts
the `sheprd mcp config` snippet on the pasteboard. A dedicated page waits
until there is more to configure, such as per-tool allow lists or HTTP.

## Bounds and safety

- No listener: a client can reach the app only by starting the user's own
  `sheprd` binary, the same reach the CLI already gives any local process.
  The switch keeps this opt-in.
- Every request and response stays within `MAX_MESSAGE`. Larger structured
  output is cut down the way the CLI already bounds it (for example
  `printable`), never streamed without limit.
- Destructive and outward actions keep the app's dialogs, and the dialog
  names the MCP client.
- Terminal content and page text a tool returns are untrusted data for the
  client, as they are for the CLI. We do not process them further.

## Tests

- `sheprd-mcp`: `initialize` negotiation (supported, unsupported, missing),
  `ping` during a running call, unknown method, malformed JSON, a refused
  batch, an oversize line that is refused without being buffered, a
  notification that must get no reply, cancellation dropping the reply, and
  ordered calls. Each topic goes in its own file under `tests/`.
- Tool table: names unique and valid (`^[a-zA-Z0-9_-]{1,64}$`), every schema
  an `object`, every row's parser accepting its documented arguments and
  refusing unknown ones, and every acting tool not marked `readOnlyHint`.
  Compare against the table, not a hard-coded count.
- Gate: a headless control-server test showing that `via: Mcp` is refused
  with the switch off and served with it on; `tools/list` is empty and
  `tools/call` refused when off; `Caller` round-trips with and without
  `via`, and an older `Caller` still decodes.
- Build: `cargo check -p sheprd-gpui --no-default-features` without `mcp`
  (no MCP symbols, no Settings row) and with `--all-features`.

## Docs

- `docs/cli.md`: a "MCP" section with `sheprd mcp` and `sheprd mcp
  config`, the client snippets, the tool table, and the switch.
- `README.md`: one line under features.
- The managed skill does not change: agents in Herdr panes keep the CLI.

## Phases (one PR each)

1. `sheprd-mcp` crate: JSON-RPC, `initialize`/`ping`/`tools`, the stdio
   loop, and tests.
2. The gate: the Cargo feature, the `[features] mcp` flag with
   `#[cfg]` support in `features!`, Fluent messages, `Caller.via` with
   protocol 16, and the server's refusal.
3. `sheprd mcp` with the read-only tools, the `dispatch`/`finish` split,
   and `sheprd mcp config`.
4. Acting tools, with dialogs naming the MCP client.
5. Docs, the Settings copy button, and a manual check with Claude Desktop
   and Codex.

## Where it stands

All five phases are in. Differences from the plan above:

- Tools build typed `ControlCommand`s and run the CLI's own `dispatch`,
  rather than control-socket requests directly, so commands that need no app
  (memory, checkpoints) work the same. `sheprd mcp` stamps every request its
  thread sends with `Via::Mcp`, so no command can reach the app unmarked.
- The client is named by a flash over the window's terminal when an MCP
  request opens a dialog, not inside each dialog. A dialog drawn over that
  spot may hide it.
- Settings > General shows an **MCP client setup** row under the flags,
  whose Copy button works while the switch is on.
- Memory and checkpoint tools use the directory the client starts
  `sheprd mcp` in. Clients that start servers from `/` (Claude Desktop) see
  no repository there.

## Machine tools (planned)

Let an MCP client drive a Sheprd virtual machine (`sheprd machine`): see
its screen, click, type, press keys, and run commands in the guest. This
controls the guest only, never the host desktop. A disposable macOS or Linux
the agent reserves is the point: clients without a shell (Claude Desktop,
Cursor or Zed chat, moltis) gain computer use, and the person's own desktop
stays out of reach.

### What exists

- Every action has a CLI command already: `machine list|agent|claim|release|
  exec|screenshot|click|type|key`, with `--host` for a borrowed machine.
  Tools stay `Spec` rows that build a `ControlCommand::Machine`, as v1 does.
- The guest agent (`sheprd-machine-protocol::Request`) answers `Screenshot`
  (PNG), `Frame { width, quality, since }` (a scaled JPEG), `Click`, `Type`,
  `Key`, and `Exec`. It has no scroll, drag, pointer move, or key hold.
- `sheprd-machine-screen` holds the JPEG frame limits and validation.

### Decisions

| Question | Decision |
| --- | --- |
| Screenshot | `machine_screenshot` sends one MCP `image` content (`image/jpeg`), not the PNG: a full Retina PNG exceeds `MAX_MESSAGE` (256 KiB). `sheprd mcp` runs the existing `machine screenshot` into a private temporary file (`tempfile`, removed when the call ends), then scales it to at most 1280 pixels on its longest edge and lowers JPEG quality (80, 65, 50), then the size by a quarter down to 480, until it fits; past that floor it refuses. No app or protocol change, and the PNG never crosses the control socket. `structuredContent` gives `{name, width, height, screen_width, screen_height, click_scale}`. |
| Coordinates | Input tools take coordinates in the last screenshot's pixels, as the CLI's `click` does in its PNG's pixels. `sheprd mcp` keeps each machine's last scale for the session and maps them back to screen points; a tool given no prior screenshot uses screen pixels and says so. |
| Image content | `sheprd_mcp::Content` gains `Image { data, mime_type }` (base64). Text stays the only other kind. |
| Reservation | Every input or `exec` tool requires the caller's claim on that machine, and refuses with `not_claimed` otherwise, so two agents never type into one screen. Reading (`list`, `agent`, `screenshot`) needs none. |
| Claim owner | Claims are keyed by a Herdr pane or core terminal today, and refuse other callers (`machine_claims::owner`). An MCP session started outside Herdr gets an owner of its own, `Via::Mcp` plus a per-process session id, which ends when `sheprd mcp` exits. Its 15 idle minutes and renewal stay the same. |
| Annotations | `machine_list`, `machine_agent`, `machine_screenshot`: `readOnlyHint`. `machine_click`, `machine_scroll`, `machine_drag`: `Changes`. `machine_type`, `machine_key`, `machine_exec`: `destructiveHint`, as they can delete files or send messages inside the guest. |
| Gate | Machine tools sit behind the `[features] mcp` switch like the rest, and also behind a second switch, `[features] mcp_machines = false`, since they give an unattended client a whole computer. |
| Borrowing | `--host` stays the person's decision: a tool reaching another computer opens the borrow prompt there, named with the MCP client, as the CLI does. It comes last (phase 4). |
| Shape | Tool names and arguments follow the action set models already know from computer-use tools (screenshot, click, double-click, right-click, type, key, scroll, drag, wait), so prompts carry over. |

### Tools

| Tool | CLI equivalent | Phase |
| --- | --- | --- |
| `machine_list` | `machine list` | 1 |
| `machine_agent` | `machine agent NAME` | 1 |
| `machine_screenshot` | `machine screenshot` (JPEG `Frame`) | 1 |
| `machine_claim`, `machine_release` | `machine claim\|release` (`wait` bounded at 600 s) | 2 |
| `machine_click` | `machine click` (`button`, `count`) | 2 |
| `machine_type`, `machine_key` | `machine type\|key` | 2 |
| `machine_exec` | `machine exec` (timeout at most 600 s; output bounded as `cloud exec`) | 2 |
| `machine_scroll`, `machine_drag`, `machine_move` | new CLI commands too | 3 |
| `machine_wait` | new: wait until two `Frame` hashes match, bounded | 3 |
| all of the above with `host` | `--host HOST` | 4 |

Left out: `machine new|delete|set|suspend` and `image save|delete`. They
change disk or capacity, and already end in a Settings notice for the
person.

### Guest faults

Agents meet these far more often than people do:

- `machine key NAME ctrl+fn+f` left Control held in Sheprd Agent
  (`vm-stuck-control`): `key` set the modifiers only as flags on the key's
  events, so when a shortcut swallowed the key's release the session kept
  Control down. **Fixed in phase 2**: the agent now presses each modifier as
  its own key and releases them in reverse order after the key. Confirm in
  a VM once the new agent is installed there.
- `machine screenshot` can show only the wallpaper on the shared macOS VMs
  (`vm-native-window-capture`). The note ties it to Sheprd's own windows
  (an idle GPUI window keeps an old frame, and an exec'd binary shows no
  window), not to capture in general, so it stays open: phase 3's
  `machine_wait` and a click before capturing are the workarounds to try.

### Phases (one PR each)

1. `Content::Image`, the `mcp_machines` switch, and the read-only tools
   with JPEG screenshots and coordinate scale. **Done**: the switch shows in
   Settings > General, `sheprd mcp` lists and serves the tools only with it
   on, and the app refuses MCP virtual machine requests while it is off.
2. MCP claim owners, then click, type, key, and exec requiring a claim;
   the stuck modifier fix above. **Done**: `Via::Mcp` carries a random
   per-process `session` (control protocol 37), which owns reservations
   apart from panes; the app refuses MCP input and commands without the
   caller's own reservation; `sheprd mcp` scales clicks by the last
   screenshot and releases what the client still holds when it disconnects.
3. Guest agent `Scroll`, `Drag`, and `Move` requests (macOS and Linux
   agents), their CLI commands and tools, and `machine_wait`. **Done**:
   `sheprd-machine-protocol`, `macos/sheprd-machine-agent`, and
   `linux/sheprd-machine-agent` implement `scroll`, `drag`, and `move`;
   control protocol 38 adds `machine scroll|drag|move|wait` and their MCP
   tools with screenshot-pixel scaling and frame-hash settling.
4. `host` on every tool, with the borrow prompt naming the client. **Done**:
   every `machine_*` tool accepts optional `host`, scales and claims are
   tracked per `(host, name)` and released on disconnect, remote driving
   requires a remote claim (going through the borrow prompt naming the MCP
   client unless always allowed), and lending owners use a non-reversible
   hash of the MCP session ID.

### Tests

- The tool table checks still cover the new rows: input tools are not
  `readOnlyHint`, and `type`, `key`, and `exec` are `destructiveHint`.
- A screenshot reply stays within `MAX_MESSAGE` for the largest screen
  (`MAX_SCREEN_DIMENSION`), and too small a quality floor is refused.
- Coordinate mapping round-trips at scales 1 and 2 and for a resized frame.
- An input tool without a claim is refused; an MCP claim ends when its
  session does; a pane's claim and an MCP claim refuse each other.
- With `mcp_machines` off, the tools are not listed and every call is
  refused, in `sheprd mcp` and by the app.
- An opt-in live test drives a sandboxed machine through `sheprd mcp`:
  claim, screenshot, click, type, key, release.

## Later

- Streamable HTTP on `127.0.0.1` with a token, for clients that cannot start
  processes.
- `notifications/tools/list_changed` when the switch flips, so clients need
  not reconnect.
- Resources: the memory index and the current PR as readable resources.
- `sheprd-acp memory-mcp` and `thread-mcp` on the same crate.
- Per-tool allow lists in Settings.
- A `directory` argument for memory and checkpoint tools, for clients that do
  not start servers in the project.
- The client's name inside each dialog rather than in a flash beside it.
