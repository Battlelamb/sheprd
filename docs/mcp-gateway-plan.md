# Plan: MCP gateway

One place in Sheprd's Settings to add the MCP servers a person uses (Linear,
Notion, Sentry, a local command, and so on), sign in to each once, and have
every agent they switch between use them: Claude, Codex, OpenCode, and any
other ACP agent, on each fleet computer that supports MCP sync. Sheprd keeps
and refreshes the tokens without exposing them to agents. Read `AGENTS.md`
first. Its rules apply throughout.

This is the reverse of `docs/mcp-plan.md`, where Sheprd is an MCP server for
other clients. Here Sheprd is an MCP client of the person's servers and hands
them on to its agents.

See the [setup guide](mcp-gateway.md) for the current behavior.

## Starting point

- `crates/sheprd-acp/src/mcp.rs` gives each chat's agent its stdio MCP
  servers (the thread reader and the rail): ACP agents in `session/new` and
  `session/load`, Claude with `--mcp-config`, Codex with `-c mcp_servers.*`.
  `app.rs` builds the list; `restore/core.rs` passes none today.
- `crates/sheprd-review` already has Streamable HTTP MCP (`mcp.rs`) and OAuth
  2.0 + PKCE with RFC 9728 discovery, RFC 8414 metadata, RFC 7591 dynamic
  client registration, a loopback callback, and refresh (`oauth.rs`,
  `store.rs`), written for Greptile.
- `crates/sheprd-mcp` is a bounded stdio MCP server core.
- `crates/sheprd-credentials` stores secrets in the platform store or a
  private `0600` file.
- `crates/sheprd-gpui/src/mcp/setup.rs` prints MCP config for other clients.
- `crates/sheprd-remote-control` runs once per host as a user service and owns
  the relays, the end-to-end tunnel, and the fleet's signed log.

## Decisions

| Question | Decision |
| --- | --- |
| Where the gateway runs | One per host, inside the `sheprd-remote-control` daemon, behind a private Unix socket (named pipe on Windows). Not one per chat: one owner refreshes tokens, one HTTP session per server is shared, stdio servers start once, Settings has one place to ask for status, and multi-host sync has a home. |
| How agents reach it | Agents start MCP servers over stdio, and not every ACP agent takes HTTP MCP, so each chat keeps a thin `sheprd-acp mcp-gateway` forwarder. It holds no token and relays JSON-RPC to the host's gateway. |
| Without the daemon | The forwarder runs the gateway in-process. The gateway provides a per-server file lock shared by the daemon and all fallback processes. |
| Tool names | Use `SERVER__TOOL` and split at the first `__`. Server names cannot contain `__` or end in `_`. Tool names may contain `__`. |
| Secrets | Tokens, API keys, and secret environment values live in `sheprd-credentials`, never in `mcp.toml`, argv, an agent's environment, a transcript, or a log. |
| Multi-host | Fleet computers sync server records in a separate encrypted `PURPOSE_MCP` session. Each sign-in's home host keeps the refresh token and supplies short-lived access tokens on request. |
| Who gets it | Every chat agent by default when a server is enabled. Agents in plain terminal tabs get it through an explicit "Add to…" action. |

## Shape

```text
Settings > MCP ──► mcp.toml [mcp]          (servers, no secrets)
                   sheprd-credentials      (tokens, keys, secret env)

chat: sheprd-acp ──stdio──► sheprd-acp mcp-gateway (forwarder, per chat)
                                   │ private socket
                                   ▼
                  sheprd-remote-control: gateway (per host)
                    ├─► peer gateways (PURPOSE_MCP over the fleet tunnel)
                    ├─► Linear   (HTTP + OAuth, refreshed here or fetched
                    ├─► Sentry    from the sign-in's home host)
                    └─► local cmd (stdio, one per workspace when cwd matters)
```

## Phases

### 1. Generic MCP client and OAuth

- Move the Streamable HTTP transport and the OAuth flow out of
  `sheprd-review` into a `client` feature of `sheprd-mcp`, without
  Greptile's defaults. `sheprd-review` then uses it, so one OAuth
  implementation remains.
- Add what arbitrary servers need: discovery from a 401's
  `WWW-Authenticate` header, the `resource` parameter (RFC 8707) that MCP
  2025-06-18 requires, the scopes each server advertises, and a pasted client
  ID for servers without dynamic registration.
- Keep the existing bounds: response size, tool pages, timeouts, no
  redirects, bearer redaction.

### 2. Config and secrets

- Each server in the `[mcp]` table of `mcp.toml` has a unique name of 1–64
  ASCII letters, digits, hyphens or underscores. Reject double and trailing
  underscores so the separator always begins immediately after the name.
  Store either a `url` or a `command` with `args` and non-secret `env`, plus
  `enabled` and `auth` (`oauth`, `bearer`, `header`, or `none`).
- Credentials keyed per server in `sheprd-credentials`, with the home host
  and expiry beside the token.

### 3. Per-host gateway

- In `sheprd-remote-control`: read the config, connect to enabled servers
  lazily on the first `tools/list`, cache tool lists, and answer
  `notifications/tools/list_changed` when servers change.
- Before enabling fallback, implement refresh locking in the gateway.
  `Config::credential` takes `mcp-<server UUID>-refresh.lock` before reading
  the latest credential and holds it through the refresh and replacement
  write. A waiter reuses a replacement if another process already renewed
  the rejected token. Release the separate `mcp.lock` during network I/O
  and recheck the saved credential before writing so sign-out wins.
- Refresh an access token shortly before expiry, and once on a 401 before
  retrying. When refresh fails, the tool returns an error that says to sign in
  again in Settings > MCP.
- Stdio servers start once per host, or once per working directory when the
  server is marked as depending on it.
- The private socket is restricted to the user (private directory and socket on Unix, the
  pipe's ACL on Windows). Bounds on connections, tools per server, message
  size, and call time.

### 4. Giving it to every agent

- `sheprd-acp mcp-gateway`: a `sheprd-mcp` server forwarding to the socket,
  falling back to the in-process gateway when no daemon answers.
- Add `Server::gateway()` to the list in `app.rs` beside the thread and rail
  servers whenever a server is enabled, and to the restore path in
  `restore/core.rs`, so restores and agent switches keep it.
- Settings > MCP offers "Add to Claude Code / Codex / Cursor…" for terminal
  agents, reusing `setup.rs`.
- Import: read servers already in `~/.claude.json` and `~/.codex/config.toml`
  and offer to move them into Sheprd, so an agent does not see each twice.

### 5. Settings > MCP

- Installed: one row per server with its state (connected, needs sign-in,
  waiting for its home host, error), tool count, hosts where it works, and
  sign-in, toggle, and remove actions.
- Recommended: search and a curated list of hosted servers. Check each URL
  against the provider's documentation when adding it.
- "Add MCP server": a URL or a command; Sheprd probes it and starts sign-in.
- Built from the existing settings components. Sign-in shows its pending state
  within 50 ms and each step after (discovering, browser opened, exchanging,
  connected), per the UI feedback rules.

### 6. CLI, docs, and tests

- `sheprd mcp servers list|add|remove|enable|disable|sign-in|sign-out|status --json`,
  with help and `docs/cli.md`, per the CLI contract.
- `docs/mcp-gateway.md` for users; the crate map updated.
- Tests: a fake OAuth + Streamable HTTP server covering discovery,
  registration, sign-in, refresh, rotation and a 401 retry. Check that a
  second file handle cannot acquire the refresh lock during rotation.
- Verify that `a__b__c` routes to tool `b__c` on server `a`. Reject server
  `a__b` with tool `c`. Also reject `a_` to keep `a___c` unambiguous.
- Check gateway registration for ACP, Claude and Codex after restore, the
  forwarder's fallback and the absence of secrets in argv, env and logs.

### 7. Multi-host sync

Keep the signed fleet log and its checkpoints unchanged. Older builds reject
unknown operation tags (`control/fleet/body.rs`). An unreadable parent could
block later operations, including member removals. Adding server records to
the checkpoint state would also change its hash.

#### A separate session between fleet computers

- Add `PURPOSE_MCP` to the recognized purposes and dispatch it after the
  fleet proof in `relay/serve.rs`. Use the existing end-to-end encrypted
  tunnel. Only current computer members participate. Phones are excluded.
- Advertise `exchange::LEVEL` 3 in `control/fleet/exchange.rs`. Dial
  only after the peer's own `Hello` advertises level 2 or higher. Skip
  unknown or older peers because an unrecognized first byte can reach SSH.
  Wait for an MCP acknowledgement and verify the peer’s proof. Recheck sync
  and membership and read the latest records before sending to each peer.
  Level 3 also accepts a fingerprint of the rejected token on a 401.
  Request the current grant from level 2 peers without forcing rotation.
- Keep the minimum level for `Roster`, `Below` and larger fleets at 1.
  In `fleet/spread.rs`, make the admission checks use that fixed minimum
  so raising the advertised level leaves existing fleets working.

#### Server records

- On connection and after edits, exchange bounded batches of records keyed by
  stable server ID. Include the name, URL or command, non-secret arguments
  and environment, enabled flag, auth kind and home member ID. Keep all
  secrets out of these records.
- On each edit, increment the highest counter seen for that server. Keep
  the greater `(counter, writer member ID)` pair so concurrent edits resolve
  the same way everywhere. Retain a versioned deletion marker so an offline
  peer cannot restore an older copy when it reconnects.
  Apply deletions first and retry name conflicts on later exchanges.
  Local disabling and removal remain available while sync is paused.
  Approving an unchanged target leaves the shared version and writer intact.
- When the fleet or local member identity changes, keep previous servers
  local with their approval status intact. Drop old deletion markers and
  borrowed tokens. Require an explicit action to share each server again.

#### Credentials and removal

- Only the host where the person signed in holds and rotates the refresh
  token. Other computers request a short-lived access token directly from
  that home over `PURPOSE_MCP` on first use, near expiry or once after a
  401. Cache it in the local credential store. Only grant tokens with a
  known expiry at most one hour away. Keep API keys, secret headers and
  command environment secrets local to each computer.
- Require local approval of received definitions before connecting or
  launching a command. Bind secrets to the server ID and exact target.
  A remote edit cannot grant local approval.
- Include recent successful connections in the reply to a sync request.
  Keep this transient status out of the settings and the fleet log.
- Recheck membership before releasing credentials. As soon as a daemon
  learns of a removal, close that member's sessions and refuse new requests.
  Already issued access tokens may remain valid until expiry.
- If the home is offline, use a valid cached token until it expires. If
  the home was removed, stop using its credentials immediately. When a new
  token is needed and the home is unavailable, show "waiting for HOST" and
  **Move sign-in here**. Save the new credential before publishing the new
  home member ID. Sign-out invalidates pending browser sign-ins on this host.

Test mixed versions (including large fleet admission and removal), malformed
and oversized frames, concurrent edits, deletion across reconnects, token
rotation, offline expiry, moving a sign-in and removal during a session.

## Agent and mobile controls

- Each server can limit the agents and tool names it allows. Check both
  when listing tools and when forwarding a call.
- [Mobile management](mobile-mcp.md) keeps the basic paired API and adds
  feature-gated discovery, configuration, access, health and desktop review.
  The private gateway enforces local folder and process rules. Only existing
  server records participate in fleet sync. Keep executable approval, secret
  entry and OAuth on the computer.
