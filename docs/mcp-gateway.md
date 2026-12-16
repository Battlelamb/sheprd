# Share MCP tools across agents

Open **Settings > MCP** on the computer running your chat. Add a server once
and switch between Claude, Codex and MCP-capable ACP agents. A tool called
`search` on a server named `issues` appears as `issues__search`.

## Connect a server

For browser automation (**Playwright MCP** and **Browser MCP**), open
**Settings > Browser** to add either preset, toggle Playwright headless mode,
or open their extension and setup links. Both write to the same gateway
configuration managed here.

1. Pick a recommended provider, import a server, or enter a name and a
   Streamable HTTP endpoint or executable. Use letters, digits, hyphens and
   underscores in the name. Reserve `__` for the tool separator and avoid a
   trailing underscore. HTTP requires HTTPS except on loopback.
2. For an executable, enter arguments as a JSON array, for example
   `["--stdio"]`. Use **Run in the chat folder** for servers that depend on
   the project directory. Other servers start in your home directory.
   A command runs with your account's permissions. Review the executable,
   arguments and environment before allowing it, especially on another host.
   Commands that receive secrets require an absolute executable path. If
   you run an interpreter, use a trusted absolute path for the script too.
   Only run these commands in folders whose contents you trust.
3. Optionally restrict agents and tools with comma-separated names such as
   `claude,codex` and `search,get_issue`. Use the upstream tool names without
   the server prefix. Tool names can include dots, hyphens, underscores and
   ASCII letters and digits, up to 128 characters. Empty lists allow all.
   Use `custom` for a custom ACP command and `external` for terminal clients.
   These filters control what Sheprd presents. They do not isolate programs
   running as your OS user.
4. Choose authentication and **Save**. Use **Sign in** on the saved row for
   OAuth. Complete sign-in in your browser on this computer. Enter a public
   client ID before saving if your provider requires one. Sheprd checks the
   resource and issuer in discovery documents and connects directly for
   OAuth, bypassing proxy settings. OAuth requires public HTTPS destinations
   except at the exact origin of a configured IP address or localhost URL.
5. For a bearer token or custom header, select **Edit** on the saved row.
   Enter the secret in the masked field and choose **Sign in**. A custom
   header name must begin with `X-`. For a command, save the list of secret
   variable names first, then supply their values as a JSON object in that
   same field. Only the launched server receives those environment values.
6. Select **Test connection** to list the available tools. This can start
   the executable. A workspace-specific server is tested in the home
   directory. Start a new chat or switch agents if this is your first
   enabled server. Existing gateways notify clients when settings change.
   Native agents without MCP support cannot use the gateway.

The gateway checks up to eight servers at once. After one second it returns
the tools that are ready. If more tools arrive, it asks connected clients
to list tools again. Clients that ignore these notifications may need a
manual refresh or a new chat. For HTTP servers, the first list or tool call
after a minute refreshes the cached tools, even if the server sent no
notification. An OAuth retry also invalidates the previous tool list.

Never put secrets in a URL, command, arguments or regular environment
settings. Sheprd saves those fields in the `[mcp]` table of `mcp.toml`
beside its other settings. They may be shared. Credentials use the platform
credential store. Unsigned macOS builds use a private file. Linux users
without Secret Service can explicitly set `allow_plaintext = true` under
`[mcp]` to use a local mode-0600 file. Changing stores does not move secrets.
Changing the target or authentication settings erases the old credentials.
Removing a server also clears its saved credentials on each computer that
applies the removal. Restoring the old settings requires a new sign-in.

**Import from Claude or Codex** reads compatible entries from
`~/.claude.json` and `~/.codex/config.toml`. Check each argument before
saving. Re-enter authentication in Sheprd. After testing, remove the original
entry yourself if the client lists the tools twice. Sheprd leaves both files
unchanged. For a separate terminal client, copy its setup at the bottom of
the page. The client starts `sheprd mcp gateway` on standard input and output.

## Use a sign-in on another computer

1. Enable **Turn on fleet sync** on both computers. Both need a running
   Sheprd remote-control daemon, fleet membership and a build that supports
   MCP sync. Allow a sync cycle (normally 30 seconds), then choose **Refresh**.
2. On the computer holding your sign-in, select **Share with fleet** on the
   server. This makes the configuration available to fleet computers and
   allows eligible computers to request temporary access tokens. Peers also
   exchange which shared targets connected recently. Share
   only with a fleet you trust. Enablement, edits and removal also sync.
3. On the receiving computer, refresh, choose **Edit**, inspect the server
   and choose **Approve on this computer**. Approval stays local and cannot
   undo another computer’s edits or removals. Remote changes can require
   approval again. Install any executable locally. Enter static API keys,
   custom header values and secret environment variables separately on
   each computer.

If two servers have the same name, this computer keeps its existing entry
and continues syncing the other changes. Rename one of the servers to let
both appear on the next sync.

Choose **Refresh** to see the local gateway's connected tool count and
computers that recently used a shared connection. Each peer reports
successful connections from the last ten minutes. Reports expire after
90 seconds without an update. The status is a hint, independent of approval.

The home computer refreshes OAuth credentials. A peer can receive an access
token with at most one hour left and a known expiry. Providers issuing
longer-lived or nonexpiring tokens may require a separate local server
entry. When the home goes offline, the peer can use its cached token until
expiry. To change homes, choose **Move sign-in here** and complete a new
browser sign-in. The home changes only after this computer saves the new
credential. Wait for the updated home to sync. When multiple computers
report the same rejected token, the home renews it once. Older computers
that cannot identify the rejected token can still get the current grant,
but may need to wait for expiry before it renews.

**Sign out** stops commands that received this server’s secrets across all
local workspaces, clears its credentials and invalidates pending browser
sign-ins. On a borrowing computer it also withdraws local approval.
Previously issued access tokens can remain valid until expiry. Revoke them
at the provider if you need immediate revocation.

**Pause fleet sync** stops exchanges on this host. It does not erase copies
already received by other computers. You can still disable or remove a
shared server locally while paused. Those changes sync when you resume,
subject to the usual version ordering for concurrent edits.

If you join a different fleet or rejoin with a new member identity, the
next sync keeps your previous servers as local entries. Unapproved servers
still need approval. Your own sign-ins stay on this computer and Sheprd
discards access tokens borrowed from the old fleet. Choose **Share with fleet**
for each server you want to make available again.

## Check status

- Open [Settings > MCP on iOS or Android](mobile-mcp.md) to manage a
  paired computer, discover servers and see cached tools by agent and folder.
  Review new targets and complete browser sign-ins on that computer.
- Run `sheprd mcp servers status --json` for saved state. Use **Test
  connection** for a live check. See [CLI commands](cli.md#mcp).
- Without a local daemon each client runs its own gateway. Local tools work,
  and a process lock serializes token refresh. Borrowing requires the daemon.
- The separate **MCP server** switch in **Settings > General** controls tools
  that let clients drive Sheprd itself. You can leave that switch off.
