# Manage MCP from iOS and Android

Open **Settings > MCP** and choose the paired computer that runs your chat.
The phone remembers that computer. Switching computers changes the server
list, access rules and pending request. MCP sign-ins belong to the tool
server. They leave your model provider, model selection and saved agent
choices alone.

## Connect a server

1. Open **Discover**. Search the computer's recommendations or add an HTTPS
   endpoint, an executable with a JSON array of arguments, or one server
   pasted as JSON under `mcpServers` or `mcp_servers`. Paste keeps only the
   name, target and arguments. Check the authentication method again.
2. Alternatively, **Find Claude and Codex servers** reads compatible entries
   on the selected computer. Choose up to eight entries with distinct names.
   Existing agent configurations stay in place. The phone receives source,
   name, transport kind and an opaque selection ID. Sheprd reads the files
   again on submission and rejects changed entries.
3. Choose agents, tools and workspace folders. These choices apply to every
   server in an import. Empty agent and tool lists in the protocol mean all.
   To limit tools before connecting, enter upstream names without the server
   prefix. To deny every folder, turn off the listed folders and the default
   for other and future folders.
4. Submit the request. Open **Settings > MCP** on the computer and choose
   **Refresh**. Check the full target, arguments, permissions and every
   imported entry. Commands run as the computer user and can read local
   files. Decline unfamiliar commands. Approval enables the new servers.
5. Select the server on the phone. For OAuth, request sign-in and approve it
   on that computer. Complete sign-in in its browser. The phone follows the
   request through the browser step and reloads the result. Taking over a
   shared OAuth sign-in moves its home to this computer.
6. For a bearer token, custom `X-` header or secret environment variable,
   enter only the header or variable **names** on the phone. Enter values
   in the [computer's masked field](mcp-gateway.md#connect-a-server).
   Never include secrets in arguments, public client IDs, URLs or pasted
   configurations. Detection of secret-looking arguments is best effort.
7. **Test connection** lists tools and may launch a command in the home
   directory. **Reconnect** also closes idle sessions for this server
   across agents. Retry after active calls finish. A workspace-specific
   command starts separately in the chat folder when used there.

## Understand availability

**Agent tools** shows the last initialized tools for an agent and folder,
filtered by current settings. It never launches an executable just to fill
the page. A missing cache entry can mean the agent has not connected yet,
an upstream is busy or discovery is still running. Long lists are marked
as shortened. New or restored chats pick up the gateway when an approved
server is enabled for that agent. Running clients can refresh tools. If
the gateway was absent at launch or the client ignores updates, start a
new chat or switch agents. Native Pi lacks MCP support. ACP adapter support
varies.

Folder rules follow the canonical working directory supplied by the
forwarder. Two workspaces with the same directory share one rule.
Subdirectories, moved folders and new worktrees use the default unless
listed separately. The page can show up to 256 workspace entries.
Turning off process sharing gives each agent its own upstream session.
Chats using the same agent can still share it. Folder rules and session
reuse stay local even on a shared server. These are routing controls for
the gateway. Programs running as the same OS account can access that
account's files directly.

Fleet sync and sharing a particular server are separate choices. Both
require computer approval. Agent and tool filters, enabled state and
removals of shared servers can propagate to other computers. Changes
received there require local approval before use. Pausing sync preserves
existing copies. See [gateway sharing and sign-out](mcp-gateway.md).

## Compatibility and recovery

- The paired API keeps `GET` and `POST /api/v2/mcp` for older phones.
  New clients read `GET /api/v2/mcp/manage` and check schema 1 and its
  feature list. A missing route or unknown schema falls back to basic list,
  enable, disable and sign-out. Update computers without either API.
- `GET /api/v2/mcp/imports` is explicit. `POST /api/v2/mcp/manage` accepts a
  bounded 32 KiB tagged request. Existing server changes use a UUID and
  opaque revision. The host rechecks approval and stale edits. Reducing
  access can apply immediately. Expanding it requires desktop review.
  Use `sheprd mcp servers status --json` for local policies, gateway health
  and cached names. The fleet exchange keeps its existing record format.
- A disconnected phone cannot make changes. Refresh after reconnecting or
  after an uncertain result. Writes are never queued for later delivery.
  A phone can have one outstanding review per host. It can cancel before
  desktop approval. Requests live in daemon memory for ten minutes, with
  up to 32 entries. Reopening the page recovers the phone's active review.
  After expiry or a daemon restart, check the saved state before retrying.
- Keep the gateway and computer app up to date together. A pre-policy
  gateway with a strict settings decoder cannot read local folder or
  process rules. Restore the default policy on the newer version before
  downgrading. Hosts exchanging server definitions need no folder IDs.

## Manual QA

Use disposable profiles, a mock provider and synthetic servers. Verify a
declined command starts no process, then approve and list a test tool.
Check two agents in two folders, a new worktree, separate processes, a
running call during reconnect and access revocation after discovery.
Exercise browser cancellation, sign-out during callback, locked storage,
duplicate imports, changed targets and pausing fleet sync. Switch computers
during a pending request, disconnect during submission and resume. Check
a basic host, an unsupported host, large text, VoiceOver, TalkBack, rotation
and back navigation on both platforms.
