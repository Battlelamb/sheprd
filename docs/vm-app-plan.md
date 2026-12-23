# Sheprd VM app

**Status:** all nine steps are built.

Turn `SheprdVMMenuBar.app` into an app with a window and settings, so a person
can see who is using their virtual machines and manage them. The menu bar item
stays, as a small panel. The app keeps working without Sheprd installed.

**Mockup:** [`mockups/vm-app/index.html`](mockups/vm-app/index.html). The
layout is decided: a sidebar (Overview, machines, Images, Agents, Activity),
with Overview showing the machines in use and a timeline of today, by machine
or by project. Every agent is shown with its project and worktree.

The broker itself is described in [machine-broker-plan.md](machine-broker-plan.md).

## What exists on `main`

| Need | Today |
| --- | --- |
| Start, suspend, stop, take over, clone | Built, in the broker and the menu |
| See and control a screen | Built (#2595): an AppKit window fed by `viewer::ViewerSession`. #2601 adds Take Over to it |
| Make a Linux machine | Built (#2588): `create_linux`, with progress in `status` |
| Make a macOS machine | Only Sheprd.app can; the menu bar opens it |
| Agent name | `Owner { id, label, kind }`. No project or worktree (added by step 1) |
| Hand a machine back to an agent | Missing. `take_over` ends the agent's lease, and `handoff` gives the new lease to the caller, not the agent |
| History | At most 1,024 audit entries, in memory, lost when the broker restarts |
| Agents running in Sheprd | Not in the broker. `machine_claims.rs` keeps its own reservations in the app's memory |
| Settings | None. Network limits are refused: the backends enforce only `HostNat` |

## Decisions

| Question | Decision |
| --- | --- |
| Where rules live | In the broker. Agents reach it without the app, so a limit kept in the window would not hold |
| Wire compatibility | New fields are optional and new requests are additions, so `PROTOCOL_VERSION` stays 1. An older broker ignores the fields and refuses the requests; the app then hides what needs them |
| What a project name is | A label for the person, never an identity or a permission. The lease and the access key stay the identity |
| What is stored | Folder names, never full paths. No typed text, commands, or command output, as in the audit log today |
| One process or two | One. The window and the menu bar item share `MenuController` and the human leases it holds |
| Bundle | Keep `so.pen.sheprd.vm-menubar`, which Sheprd uses to find a running copy. Show the name "Sheprd VM" |
| UI toolkit | GPUI, once the check in step 5 passes. The controller, models, and viewer session are Rust already, so nothing crosses a language boundary. SwiftUI is the fallback |

## Broker steps

Each step is one PR, useful without the ones after it.

### 1. Project and worktree on every agent (built)

- `Owner` has `context: Option<OwnerContext>`: a `project`, and optionally a
  `worktree`, checked like `label` (128 bytes, printable) and refused when
  they are paths. It then appears in lease summaries and audit entries without further changes.
- It comes from the first source that answers:

| Source | Covers |
| --- | --- |
| `--project` and `--worktree` on `sheprd-machine-broker mcp` | Anything that launches it on purpose |
| The folder `sheprd-machine-broker mcp` starts in | Agents that start it from a checkout |
| `X-Sheprd-Project` and `X-Sheprd-Worktree` headers | HTTP clients with settings per project |
| Optional `project` and `worktree` arguments of `vm_claim` | Every other client; the tool description asks the agent to fill them |

- From a folder: the project is the repository's folder name. The worktree is
  the linked worktree's folder name, or the branch in the main checkout.
  `workspace.rs` in the client crate reads it from the files, with no Git
  process. A desktop app that starts the broker outside any checkout gives no
  project.
- Today's menu, `status`, `audit`, and "held by" errors show it.

**Checks:** a linked worktree, a main checkout, and no checkout; an old client
with a new broker and the reverse; two sessions of one access key with
different projects; over-long and control characters refused.

### 2. Agents running in Sheprd (built)

Without this, the app misses the VMs Sheprd's own chats and terminals use.

- When a broker answers, `machine_claims.rs` also claims there, with the
  workspace's project and worktree as context. A refusal from the broker
  refuses the Sheprd claim, naming who holds the machine.
- Renew and release the two together. Broker calls stay off the UI thread.
- With no broker running, everything works as today.
- `machine/broker.rs` takes the lease over when a person touches a machine in
  Sheprd. An agent in Sheprd acting on its own claim must not count as that.

**Checks:** a chat and an outside agent cannot both hold a machine; quitting
Sheprd frees its leases by expiry; a broker that starts or stops in the middle
of a claim; machines borrowed from another computer.

### 3. Hand back (built)

- `take_over` gets `keep_driver`. The agent's lease is parked instead of ended:
  its calls are refused with a new `Paused` code that tells it to wait.
- `hand_back { lease_id }` ends the person's lease and restores the agent's,
  with the same id and a fresh lifetime.
- A parked lease expires if the agent stops renewing it. If the person's lease
  lapses, the agent gets the machine back.
- `emergency_disconnect` ends parked leases too. A temporary clone is kept
  while a lease on it is parked.
- `vm_pause_for_human` followed by a take over uses the same path, so an agent
  that asked for a sign-in carries on afterwards.
- `ErrorCode` has no fallback for unknown values, so an older client cannot
  read `Paused`. Send it only to clients that say in `hello` they know it, and
  `Preempted` to the rest.

**Checks:** take over during a running command; the agent leaving while
parked; two take overs in a row; disconnecting everyone while parked.

### 4. History on disk (built)

- Keep one row per turn at a machine in SQLite, beside the broker's other
  state: machine, owner, project, worktree, start, end, how it ended, and
  counts of commands, screenshots, and inputs.
- Also keep the notable events the Activity page lists. Count frames and
  pointer moves; do not store them one by one.
- Write from one worker thread, never while holding the lease lock. If the
  file cannot be written, leases still work and the app says that history is
  off.
- After a crash, close open rows at the last time they were seen active.
- Keep 30 days, with a size limit.
- Add `history { since_ms, until_ms, limit }`, returning turns and events.

**Checks:** turns survive a restart; a crash leaves no turn open; an
unwritable or corrupt file; the existing test that typed text and commands are
never recorded, extended to the file.

## App steps

### 5. The window, with Overview (built)

- First check GPUI in a throwaway build: the status item and its panel, a
  window that opens and closes with the Dock icon coming and going
  (`LSUIElement`), the existing AppKit viewer beside it, and memory use after a
  day in the menu bar. If one fails, use SwiftUI over the broker's socket.
- Then the shell, the sidebar, and Overview: machines in use, the timeline by
  machine and by project, and a bar's details.
- Move the snapshot polling's view logic into plain models with tests, as
  `model.rs` is today. The library stays free of GPUI.
- Every action answers at once, as in the
  [UI feedback rules](engineering-guide.md#ui-feedback).

### 6. Machines, images, agents, activity (built)

- The machine page shows the live screen through `sheprd_vm::view`, straight
  from the service that runs the machine, so a Mac fresh from Apple can be set
  up before Sheprd Agent is in it. The small pictures on Overview still come
  from the agent, through `ViewerSession`. The page has Take over,
  Hand back, power, duplicate, save as image, and keep.
- New machine: from an image, or Ubuntu through `create_linux`. macOS opens
  Sheprd as today, until step 9.
- Agents lists access keys. `TokenStore::revoke` already removes one; "last
  used" is new.
- Deleting and renaming a machine or image need new broker requests, for
  people only.

### 7. Settings (built)

- The broker owns a settings file, with `settings` and `update_settings`
  requests, the second for people only.
- First: what quitting does, one slot kept for the person, what agents may do,
  the longest lease, and the defaults for new machines.
- The app alone owns open at login, notifications, and the shortcut.
- Leave out network limits until a backend enforces them. A control that does
  nothing would be a false promise.
- As built: the settings are in `machine-broker-settings.json` beside the tokens. If
  that file cannot be read, agents get the strictest rules until it is set
  again. A rule against running commands covers reading and writing files too,
  as either would do the same. The defaults apply only to machines installed
  from nothing; one made from an image keeps the image's.
- The rules hold for agents connected to the broker. They do not cover agents
  Sheprd itself runs.

### 8. The menu bar panel (built)

- Replace the nested menu with the panel: machines in use, who needs you, Take
  over, and Open Sheprd VM.
- Keep Disconnect all agents one click away.
- Update `sheprd.org/vm`, the README, and the crate map, which calls this an
  accessory app without GPUI.

### 9. Installing macOS without Sheprd (built)

Apple's installer must run in the process that owns the machine, so it moves
into `sheprd-vm`, behind the same install progress Linux uses.

As built:

- Finding Apple's newest macOS needs the virtualization entitlement as well,
  which the broker does not have. `sheprd-vm` answers `latest_macos`,
  `install`, `install_progress`, and `cancel_install`. The broker downloads
  the image and lays out the machine's files.
- `create_macos` is for people only and shares the one install with
  `create_linux`. `InstallInfo.percent` tells how much of macOS is on the disk.
  It is a field, not a new phase, so older clients can still read a status.
- `sheprd-vm`'s `hello` says it `installs`. An older service is replaced before
  anything downloads, unless it has machines: the person is then asked to stop
  or suspend them first.
- Installing takes one of the two slots, checked after the download. A stopped
  or failed install keeps the download.
- An install ends if the broker that asked for it goes away.
- Sheprd still installs macOS in its own process. Both take one lock, so they
  never share a half-finished download.

## Order

```
1 project and worktree ─┬─ 2 agents in Sheprd ──┐
                        └─ 4 history ───────────┼─ 5 Overview ─ 6 pages ─ 7 settings ─ 8 panel
3 hand back ────────────────────────────────────┘                          9 macOS installs, any time
```

Step 1 comes first: a turn saved without its project can never be filled in
later. Step 3 can run beside the others.

## Risks

- **Same-user callers.** Any program of the same user can reach the socket and
  say it is a person. "People only" stops agents connected over MCP, not local
  programs. This is so today, and the app must not claim more.
- **An older broker still running.** The broker can run as a background
  service that outlives an app update. Compare `broker_version` from `hello`
  and offer to restart it. Restarting ends every lease, so never do it silently.
  As built, the app takes a status without `settings` for an older broker.
- **#2586 changes a promise.** It adds an opt-in helper that shares the Mac
  itself. "Agents cannot see or control this Mac" would then hold for this app
  and the broker, but not for a Mac with that helper on. It also edits
  `protocol.rs`, `ops.rs`, and `mcp/`, which steps 1 and 3 touch.
- **File sizes.** `engine/tests.rs` (950 lines) and `mcp/mod.rs` (902) are near
  the 1,000-line limit. Put new code and tests in modules of their own.
