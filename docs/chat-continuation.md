# Continue a chat on another computer

In the iOS or Android chat, open **Session → Continue on another computer**.
For example, on a laptop running a private Codex chat in `northstar/harbor`,
choose the paired Linux server Atlas. The preview checks access, the provider
and the Git project. It sends repository metadata to Atlas, including the
origin, branch and object IDs. The phone gets a list of changes and the exact
conversation excerpt to review. The Git pack travels between the computers.

1. Choose the matching repository on Atlas. If there is none, review the
   proposed clone path and origin. **Clone and move to Atlas** uses Atlas's
   own Git credentials. Clone traffic and the full checkout are separate
   from the incremental transfer limit.
2. Expand the commit, staged, unstaged, new file and message lists. Check
   file contents locally if needed. Unpushed commits are relative to the
   laptop's local origin tracking refs, which may be stale. Git is never
   pushed. A branch collision shows a new branch with a move suffix.
3. Confirm **Move to Atlas** or **Clone and move to Atlas**. Keep both
   computers online. The host runs the job even if the sheet closes. Reopen
   Session to check progress. Cancel during checking or upload. Once
   verification starts, wait for the result.
4. Open the destination from the original chat. A fresh session of the same
   agent receives the excerpt as quoted context with your next ordinary
   message. If sign-in fails or the turn is interrupted, the excerpt stays
   available for the next ordinary prompt, even after a restart. Slash
   commands do not consume it. No prompt runs automatically. The original
   chat is read-only.
   Its full history, files and other panes stay on the laptop.

## Requirements and exclusions

Use current Sheprd and ACP on both Mac or Linux hosts, a working fleet
connection with source access to the destination, a paired phone on each,
and an installed, signed-in agent at the destination. The source must be a
managed, saved Herdr 2 chat in a Git root, idle and unshared. Finish turns,
permissions, background work and pending sends first. The move neither
copies nor clears drafts or sends. Another phone may have offline messages
the hosts cannot see. The original chat rejects late writes.

Git must have a branch and a common published base. Remote matching accepts
HTTPS and Git SSH forms without embedded credentials. Review again after
a change or expiry. Fetch the base or resolve divergent branches on the
destination before trying again. A new worktree restores the original tip,
index and working files separately. Ignored untracked files stay behind.
Resolve conflicts and remove unsupported submodules, LFS pointers and
unsafe paths from the changes. The incremental pack and encoded excerpt
together may use 50,000,000 bytes. Additional limits include 4,096 new
objects, 100,000,000 expanded object bytes, 4,096 changed path entries
and 256 KiB per change listing. Each materialized tree is capped at 2 GB
and 100,000 files. The host checks free space before checkout. The Git
clone itself can require additional storage for repository history.

Only complete user and assistant messages from the saved transcript qualify.
The first eligible prompt has priority, then recent messages, up to 128
entries within 64 KiB and 4 KiB per entry including quoting allowances.
The preview lists the selected text and the eligible total. Tool logs,
private notes, reasoning, attachments, provider session files, permissions,
auto-accept and other conversations stay behind. Filters reject common
credential paths and secret patterns in the excerpt and incremental Git
objects, including intermediate commits. Detection can miss secrets or
flag harmless text. A tracked file stays tracked even if ignored. Review
before sending. Only choose a computer you trust with the repository.

## Interrupted moves

**Check status** queries the same source. If preparation stopped before
the decision, **Release original chat** clears its lock. After the decision
the source stays read-only even if the activation reply was lost.
**Check activation** retries only the recorded destination. Reconnect
it and reopen the recorded chat if necessary. A late failure can leave a
clone, a branch, a worktree under `~/.herdr/worktrees/move-JOB` or a locked
incoming chat on the destination. Check those files before removing them.
A disconnected destination is never grounds for unlocking a moved source.

## Host contract

Authenticated `POST /api/v2/chat-moves` accepts the following actions.

- `identity` probes support and returns the fleet member. `grant` on the
  target authorizes that source for five minutes. It returns a job UUID.
- `preview` on the source names the pane, target and job. The target binds
  its grant to the repository metadata, agent and available choices.
  `start` accepts a reviewed choice index and an explicit clone boolean.
  Clients cannot supply checkout paths or shell commands.
- `status`, `cancel` and `recover` operate on the original pane. The
  initiating phone supplies the job to cancel. After completion, resolve
  the target member and use `locate` there with the job to find the live
  pane for the receipt's thread. Never navigate by a cached pane alone.

The fleet tunnel checks membership proof and computer access. Both hosts
recheck authorization. The source stores a private per-thread preparation
marker, then asks the ACP writer to check the revision and idle state.
The destination starts locked, verifies the new checkout and ACP session,
and saves a receipt. Only after the source records its permanent move does
it request activation. Activation is repeatable. A missing route, older host
or unsupported ACP stops the move. Existing chat operations keep their
wire format. The desktop CLI reports read-only state through
`sheprd chat status --json`. Approval stays in the paired mobile flow.
