# Machine runners and the machine broker

**Current status:**
- **Step 0 (`sheprd-machine-host`, PR #2535)** is built: machine files, images, installers, and hypervisor configuration without GPUI.
- **Out-of-process macOS VM service (`sheprd-vm`, PR #2532)** is built: a per-user `SheprdVM.app` LaunchAgent owns macOS/Linux Virtualization.framework VMs over XPC so they keep running while Sheprd restarts or updates.
- **Shared broker, standalone MCP, and macOS menu bar (`sheprd-machine-broker-client`, `sheprd-machine-broker`, `sheprd-vm-menubar`)** are now implemented: wire protocol, blocking client for Moltis/ms-hub/Sheprd/menubar, exclusive driver leases, priority wait queue, human `take_over` preemption, `emergency_disconnect`, `pause_for_human`, `handoff`, read-only watchers, disposable CoW image clones, `snapshot`/`fork`, capacity enforcement, secret-free audit log, private `0600` Unix socket server, standalone stdio & authenticated Streamable HTTP MCP endpoints with SHA-256 bearer tokens, per-user LaunchAgent/systemd service management, `HostBackend` bridged to `sheprd-vm` (macOS) and QEMU/KVM (Linux), and the native macOS menu bar app (`SheprdVMMenuBar.app`, `LSUIElement = true`, zero host privacy permissions).
- **[Standalone VM controls](cli.md#standalone-vm-broker-over-mcp)** include boot settings, guest file and clipboard transfer, incremental JPEG frames and authenticated HTTP live viewing. Desktop human input and lifecycle events already notify a running broker on a best-effort basis.
- **[Optional Mac sharing](cli.md#share-this-mac-over-mcp)** runs in a separate foreground app. It serves HTTPS with a per-owner certificate, issues temporary or explicitly saved per-agent keys and enforces view or control permissions independently of VM leases. A selected paired iPhone can approve requests, watch active sessions and stop sharing.
- **Still ahead:** wiring `sheprd-gpui` tabs/CLI onto the broker and retiring the in-process path.
- **Next:** a window, settings, and who-is-using-what history for the menu bar app: [vm-app-plan.md](vm-app-plan.md).

## Where things stand

- A virtual Mac runs inside the Sheprd app that started it
  (`crates/sheprd-gpui/src/machine/vm.rs`, `backend/apple.rs`). Its picture
  (`VZVirtualMachineView`) and its vsock device exist only in that process,
  so quitting Sheprd saves or stops every machine (`machine/quit.rs`).
- On Linux, QEMU is already a separate process. Sheprd supervises it
  (`sheprd-machine-host` `backend/kvm/process.rs`), drives it over QMP, and
  draws it over `display.sock` with its own RFB client
  (`sheprd-gpui` `machine/backend/kvm/rfb.rs`).
- Claims are kept in the app's memory, per Herdr pane or core terminal
  (`control/server/tabs/machine_claims.rs`), and per MCP session
  (`mcp/machines.rs`). They vanish when Sheprd restarts, and Moltis or
  ms-hub cannot see them.
- macOS allows two macOS VMs per computer, whoever runs them.
  `machine/lend.rs` counts every Virtualization process, including Tart's.
- Sheprd Agent answers inside the guest over vsock port 7470
  (`sheprd-machine-protocol`): screenshots, frames, input, and `exec`.

## Decisions

| Question | Decision |
| --- | --- |
| Who runs a machine | One `sheprd-machine-runner` process per running machine. A machine lives in the process that created it, so a runner outlives the app and the app can quit without saving machines. |
| Who starts runners | The broker. Until the broker exists, Sheprd starts runners itself, behind a setting. |
| How many runners per machine | One. The runner takes an `flock` on `<machine>/runner.lock` and writes `runner.json` (pid, socket, boot id). Whoever comes later reattaches to the live runner. |
| Who may drive a machine | One driver at a time; any number of watchers. A macOS guest has one console user, one keyboard focus, and one pointer, so two drivers corrupt each other's work. |
| Who wins a conflict | The person. Taking over from Sheprd or the menu bar preempts an agent, which gets a typed `Preempted` refusal. |
| How the picture reaches the app | The guest agent's frame stream by default. Apple's VNC server, or a native window the runner opens, when that is not enough (Picture). |
| How agents are kept off the host | Remote agents reach only the broker. The broker has no Accessibility or Screen Recording permission on the host, and drives machines only through their runners. |
| Parallel work | Copy-on-write clones of an image, and other Macs, not shared machines. |
| Tart, Softnet, Orchard | Read them as references (one process per VM, a control socket, network isolation, a fleet controller). Their FSL-1.1 licence forbids competing use, so do not copy their code. |

## Processes

```
 Sheprd app ─┐                          ┌─ runner "work"    (Virtualization VM, headless)
 Moltis     ─┼─ broker ─ runner.sock ──▶├─ runner "ci-1"    (Virtualization VM)
 ms-hub     ─┤  leases, policy, audit   └─ runner "ubuntu"  (supervises QEMU)
 MCP agents ─┘
```

- **Runner.** A small binary in `Sheprd.app/Contents/MacOS`, signed with
  `com.apple.security.virtualization` like the app
  (`assets/macos/Sheprd.entitlements`). It sets `NSApplication` to the
  `.prohibited` activation policy and runs its main loop with no window
  until asked for one. On Linux it wraps QEMU with the code
  `sheprd-machine-host` already has.
- **Broker.** One per user, a LaunchAgent on macOS or a systemd user unit on
  Linux (the same way `sheprd-remote-control` installs itself). It owns
  leases, policy, audit, and placement, starts runners, and serves a local
  socket for the apps and an authenticated MCP endpoint for remote agents.
- **Crashes.** A machine lives inside its runner, so a runner crash stops
  the machine. The broker sees the socket close, marks the machine failed,
  and leaves the disk as it is. A broker crash leaves runners and machines
  running; the next broker reattaches through `runner.json`.

## Runner protocol

One Unix socket per runner, mode `0600`, in the machine's folder (or a
short path beside it, as a socket path is limited to 104 bytes on macOS).
Frames are length-prefixed JSON with `sheprd-machine-protocol`'s framing.

| Request | Answer |
| --- | --- |
| `status`, `subscribe` | Phase: Starting, Running, Saving, Stopped, or Failed with a reason |
| `start`, `pause`, `resume` | Done, or a typed error |
| `save_state`, `stop { force }` | Done, or a typed error |
| `connect_agent { port }` | A connected file descriptor, passed with `SCM_RIGHTS` |
| `display` | A VNC address and password, or an RFB socket path |
| `open_window`, `close_window` | Done |
| `install { image }` | Progress, then done: the macOS installer runs in the runner too |

`connect_agent` hands over a file descriptor, as `vm::connect_agent` hands
an `OwnedFd` to `machine/agent.rs` today. The agent exchange and every
`machine_*` MCP tool keep working unchanged; they get their descriptor from
the runner. On Linux the descriptor is a connection to QEMU's `agent.sock`.

## Picture

`VZVirtualMachineView` works only in the process that runs the machine, so
a tab in the app can no longer show Apple's own view.

| Mode | How | For |
| --- | --- | --- |
| Stream (default) | The guest agent's frames, as remote viewers get them (`machine/stream.rs`) | Watching, agents, phones |
| VNC | The runner starts Apple's private `_VZVNCServer` on `127.0.0.1` with a random password; the tab reuses the RFB client | The installer and recovery, before Sheprd Agent runs |
| Window | `open_window`: the runner shows `VZVirtualMachineView` in a window of its own | Typing, full fidelity, system keys |

The VNC mode uses a private framework class, so it stays optional and is
checked at run time; the stream remains the default.

## Leases

A lease is the broker's record that one client drives one machine.

| Role | How many | May |
| --- | --- | --- |
| Driver | One per machine | Input, `exec`, clipboard, files, snapshots, suspend |
| Watcher | Any | Picture, status, the activity log |

- A lease covers the whole machine: focus inside the guest is global.
- A lease has a deadline and a heartbeat (for example 60 seconds). A
  client that dies loses its lease without anyone cleaning up.
- Clients wait in order for a held machine. The person comes before
  automations.
- `take_over` gives the lease to the person at once; the agent gets
  `Preempted`. `pause_for_human` lets an agent ask the person to do a step
  it cannot, such as signing in.
- `handoff(lease, to)` passes a running machine on with its state, for
  example from an ms-hub setup to a Sheprd chat.
- Only the broker talks to runners. A watcher gets no agent descriptor and
  no input, so the lock is enforced, not advisory.
- Leases replace `machine_claims.rs` and the MCP session claims, survive an
  app restart, and are shared by every client.

| Broker request | What it does |
| --- | --- |
| `images`, `capacity` | Golden images; free slots here and on lending Macs |
| `claim { image or machine, owner, ttl, policy }` | A lease, on a fresh clone unless a machine is named |
| `renew`, `release` | Keep or end a lease; a released clone is reset or deleted |
| `watch`, `take_over`, `handoff` | As above |
| `snapshot`, `fork` | Save a point to return to, or branch a machine to try variants |

## Safety

- **The host is out of reach by construction.** The broker is never granted
  Accessibility or Screen Recording, so macOS itself refuses it the host's
  desktop. Builds that can drive the host are a separate feature, off by
  default.
- **Network.** A machine reaches the internet but not the host or the LAN:
  host-only or filtered networking, with a domain allowlist as an option.
  Apple's NAT lets a guest reach host services listening on every address,
  so the default must not be plain NAT.
- **Nothing shared by default.** No shared folders, clipboard, or SSH agent
  forwarding. Files go in and out through explicit requests the audit log
  records.
- **Secrets.** A task gets a scoped, short-lived credential through the
  vault's brokered lease, never the host's keys.
- **Disposable.** A claim on an image gets a copy-on-write clone, reset or
  deleted on release.
- **Audit.** Every lease, request, and file transfer, by client, without
  secret values.
- **Same user.** Socket permissions keep other users out, but not other
  processes of the same user. The promise covers remote agents, which reach
  only the broker. Runners under a separate macOS user would cover local
  processes too; that is later work.

## Capacity and other Macs

- Two macOS machines per Mac. The broker counts every Virtualization
  process, as `lend.rs` does, and queues or places elsewhere.
- Borrowing keeps `sheprd machine lend` over the host connection
  (`docs/remote-machines-plan.md`): the broker on the lending Mac answers
  instead of its app, so lending works with no app running there.

## Sharing with Moltis and ms-hub

- A small `sheprd-machine-broker-client` crate (protocol types and a
  blocking client) is all they depend on.
- Moltis adds a sandbox backend beside Docker, Apple Container, and
  Firecracker (`tools/src/sandbox/`) that claims a machine and runs `exec`
  in it.
- The Sheprd app becomes a broker client: its tabs, the `machine_*` MCP
  tools, and `sheprd machine` commands all go through leases.

## Steps

| Step | Delivers | Checks |
| --- | --- | --- |
| 0 | `sheprd-machine-host`: machine files, images, installers, configuration without GPUI | Built (PR #2535) |
| 1 | macOS runner, opt-in: start, stop, suspend, status, `connect_agent`; tabs use the stream | A machine keeps running after quitting Sheprd; agent requests work through the runner |
| 2 | Runner window and VNC mode; the installer in the runner | Install and recovery screens visible; native window types |
| 3 | Linux runner around QEMU | Tabs draw through the runner's RFB socket |
| 4 | Broker: leases, policy, audit, local socket; the app and CLI as clients | Two clients cannot drive one machine; take-over preempts |
| 5 | Broker MCP endpoint, auth, pairing, the menu-bar item | A remote agent drives a clone and never the host |
| 6 | Runner and broker by default; remove the in-process path | Today's machine behaviour unchanged for people who never use agents |

## Open questions

- Is the stream good enough for a tab, with the runner's window for typing,
  or must the tab keep Apple's view for interactive use? Keeping it means
  two ways to run a machine until step 6.
- Should quitting Sheprd suspend machines, as today, or leave them running?
  The plan leaves them running, with a setting to suspend.
- Where does the broker live: inside `sheprd-remote-control`, which already
  installs itself as a service, or as its own binary?
