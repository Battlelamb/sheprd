# Virtual Machines on Linux Hosts (KVM/QEMU)

**Status:** Proposed plan. Builds on the shared machine domain model, agent
protocol, and Linux Wayland guest work from `plans/linux-vm-wayland.md`
(Phases 1–4).

Bring full native Virtual Machine support to Sheprd on Linux (`x86_64` and
`arm64`) with interactive graphical desktops rendered directly inside Sheprd
tabs—supporting **Linux desktop VMs**, **Windows 11 desktop VMs**, and
**user-configured Custom QEMU/EFI VMs**—without the 2-VM licensing limit
imposed by macOS Virtualization.framework.

## Goals

- Create, start, interact with, stop, save as images, and clone GUI desktop
  VMs on Linux hosts directly inside Sheprd tabs.
- First-class **Linux desktop VMs** (unattended pinned Ubuntu LTS Wayland
  images matching host architecture, reusing Sheprd's existing NoCloud
  provisioning and Wayland guest agent).
- First-class **Windows 11 desktop VMs** (UEFI Secure Boot via OVMF, TPM 2.0
  via `swtpm`, `virtio-win` drivers, user-supplied Windows ISO, and a native
  Windows guest agent).
- First-class **Bring-Your-Own / Custom QEMU VMs** (`--os custom` with a
  local, user-editable `qemu.json` profile) so power users can run arbitrary
  UEFI/QEMU guests (e.g., FreeBSD, NixOS, Arch, custom Windows builds, or
  their own OpenCore macOS setups on their own hardware) inside Sheprd tabs
  with QMP lifecycle and optional guest-agent support.
- Remove the hardcoded 2-VM cap on Linux hosts: base VM admission on host
  RAM/CPU headroom (plus an optional user-configurable cap), while keeping
  Apple's 2-VM cap intact for macOS guests on macOS hosts.
- Deliver feature parity across **Settings → Virtual Machines**, the
  `sheprd machine` CLI, machine claims/reservations, saved images, guest agent
  automation (`exec`, `screenshot`, `click`, `type`, `key`), and `--host`
  remote lending/watching.
- Require **no root privileges, no `libvirtd` daemon, and no manual group
  membership changes** on standard Linux desktops where `/dev/kvm` is granted
  to the logged-in user via `uaccess`.

## Non-goals and boundaries

- **No proprietary Apple assets or license-bypass tooling:** Sheprd will never
  bundle or hardcode Apple's SMC OSK key, OpenCore images, Apple firmware, or
  macOS recovery downloaders. Users who want to run a custom OpenCore setup do
  so with their own files via the generic Custom QEMU profile.
- **No Docker/container-only virtualization:** Containers do not provide full
  graphical desktops or Windows guests and remain out of scope for `machine`.
- **No `libvirtd` dependency:** Sheprd already owns machine folders, metadata,
  images, settings, and lifecycle. Spawning QEMU directly avoids daemon setup
  and permission friction.
- **No Windows-host hypervisor backend in this plan:** Running VMs on a
  Windows host (WHPX/Hyper-V) remains a separate future effort behind the same
  backend boundary.
- **No guaranteed 3D gaming performance in Phase 1:** Reliable software-rendered
  desktop graphics (`virtio-vga` / `virtio-gpu`) come first; optional `virgl`
  3D acceleration via QEMU `-display dbus` is scoped to Phase 4.

## Linux host prerequisites and preflight

Sheprd checks host prerequisites off the UI thread (`backend::kvm::probe()`)
and surfaces actionable, distro-aware install hints in Settings and CLI errors
rather than failing with raw spawn errors.

| Component | Requirement | Role |
| --- | --- | --- |
| `/dev/kvm` | Required (read/write) | Hardware virtualization (typically user-accessible via systemd-logind `uaccess` ACL). |
| `qemu-system-x86_64` / `qemu-system-aarch64` | Required | Hypervisor matching host architecture. |
| OVMF / AAVMF UEFI firmware | Required | Standard UEFI boot (`OVMF_CODE_4M.fd`, `OVMF_VARS_4M.fd` on x86_64; `AAVMF_CODE.fd`, `AAVMF_VARS.fd` on arm64). Without a distribution package, the `edk2-*` firmware QEMU installs in its own `share/qemu` (upstream QEMU, Nix) is used. |
| OVMF Secure Boot + `swtpm` | Required for Windows 11 | UEFI Secure Boot (`OVMF_CODE_4M.secboot.fd`, `OVMF_VARS_4M.ms.fd`) and TPM 2.0 (`tpm-crb`). |
| `passt` | Optional | Fast user-mode networking without root; falls back to QEMU's built-in `user` (SLIRP) netdev. |
| `/dev/vhost-vsock` | Optional | Optional fast guest-agent transport; default uses `virtio-serial` which requires zero extra permissions. |

## Architecture and crate placement

Follow `AGENTS.md` dependency rules: protocol types stay in
`crates/sheprd-control-protocol` (no GPUI), host hypervisor details stay behind
`crates/sheprd-gpui/src/machine/backend.rs`, and every source file stays well
under the 1,000-line ceiling by splitting by responsibility.

### Backend boundary (`machine/backend/`)

Replace direct `apple::*` references in `machine/vm.rs`, `machine/configuration.rs`,
and `machine/quit.rs` with a narrow platform-selected backend boundary:

- `machine/backend/apple.rs` (`#[cfg(target_os = "macos")]`): existing Apple
  Virtualization.framework backend, unchanged in behavior.
- `machine/backend/kvm/` (`#[cfg(target_os = "linux")]`):
  - `mod.rs`: `KvmVm` handle, lifecycle methods (`create`, `start`, `stop`,
    `request_stop`, `pause`, `resume`, `save_state`, `restore`, `connect_agent`),
    and display session handle.
  - `probe.rs`: host capability discovery (`/dev/kvm`, QEMU binary, OVMF/AAVMF
    firmware search across Debian/Ubuntu, Fedora, Arch, NixOS paths, `swtpm`,
    `passt`, `/dev/vhost-vsock`).
  - `args.rs`: deterministic QEMU command-line builder for Linux, Windows, and
    Custom profiles (plus strict validation of `qemu.json` overrides).
  - `qmp.rs`: bounded JSON QMP client over `qmp.sock` (`qmp_capabilities`,
    `system_powerdown`, `stop`, `cont`, `quit`, `migrate`, `query-status`, and
    async event loop forwarding `SHUTDOWN`/`STOP` to `vm::on_backend_stopped`).
  - `process.rs`: QEMU + sibling `swtpm` child supervision, private `0700`
    runtime socket directory, and `PR_SET_PDEATHSIG(SIGTERM)` safety net so a
    crashed Sheprd never leaves orphaned VM processes behind.
  - `rfb.rs`: pure-Rust bounded RFB 3.8 (VNC) client over local Unix socket
    `display.sock` producing framebuffers and forwarding mouse/keyboard/resize
    events.
  - `swtpm.rs`: per-VM `swtpm` TPM 2.0 state initialization and process
    lifecycle for Windows 11 / TPM-enabled custom guests.

### Shared domain and protocol extensions

1. **`crates/sheprd-control-protocol/src/protocol/tabs/machine.rs`:**
   - Extend `GuestOs` with `Windows` and `Custom` (keeping `Macos` default for
     wire compatibility with older hosts/clients):
     - `GuestOs::parse`: `"linux"`, `"macos" | "mac"`, `"windows" | "win"`,
       `"custom"`.
   - Add `MachineCapabilities::linux_kvm()`, `windows_kvm()`, and
     `custom_kvm()` presets (reporting accurate `save_restore`,
     `graceful_shutdown`, and `dynamic_display` per phase).
2. **`crates/sheprd-control-protocol/src/protocol/tabs.rs`:**
   - Keep `MAX_ACTIVE_MACHINES = 2` for macOS-guest Apple hosts.
   - Add `MachineCapacity::with_limit(sheprd, others, limit)` so Linux KVM
     hosts report their actual resource-derived slot limit using the existing
     `limit` / `in_use` / `available` / `others` fields without breaking older
     clients.
   - Extend `TabOp::MachineNew` (or add additive fields) for `os`, `image`,
     and `iso` paths with safe defaults so existing callers keep creating the
     platform default.
3. **`crates/sheprd-gpui/src/machine/metadata.rs`:**
   - Add `BootMetadata::LinuxKvm`:
     ```rust
     LinuxKvm {
         profile: KvmProfile,          // LinuxDesktop | Windows | Custom
         #[serde(default)]
         serial_console: bool,
         #[serde(default)]
         tpm: bool,
         #[serde(default)]
         secure_boot: bool,
         #[serde(default)]
         agent_transport: AgentTransport, // VirtioSerial | Vsock | Tcp { guest_port } | None
     }
     ```
   - Legacy folders lacking `guest.json` continue to resolve to `AppleMacos`.
   - `GuestMetadata::validate` enforces consistency between `os`, `arch`, and
     `boot`.

## Interactive GUI display inside GPUI tabs

On macOS, `browser/page.rs` embeds Apple's native `VZVirtualMachineView`
NSView. On Linux, GPUI renders via Vulkan on Wayland/X11 where foreign child
windows do not compose reliably across compositors. Instead, Linux local
machine tabs render the live framebuffer directly inside GPUI (the same
pattern proven by `browser/remote_machine_tab.rs`, upgraded from JPEG polling
to a local zero-network Unix-socket framebuffer stream):

### Phase 1–3 display transport: local RFB over Unix socket (`display.sock`)

- QEMU exposes `-vnc unix:<runtime_dir>/display.sock,lossy=off` inside a
  `0700` private directory (no TCP port, no password needed, unreachable by
  other users or the network).
- `backend/kvm/rfb.rs` runs a dedicated background I/O thread per live VM tab
  speaking RFB 3.8:
  - Encodings: `Raw` and `CopyRect` (over a local Unix socket, raw dirty rects
    use negligible CPU and deliver sub-millisecond frame latency at 1080p–4K),
    `DesktopSize` / `ExtendedDesktopSize` (for dynamic resize), `Cursor`, and
    `QEMU Extended Key Event` (pseudo-encoding `-258`).
  - Double-buffered BGRA/RGBA pixel buffer converted into a GPUI
    `RenderImage` only when dirty rects arrive, coalesced to display refresh
    (≤ 60 Hz) and paused while no tab shows the machine.
  - Works identically across **UEFI/BIOS boot menus, Linux Wayland/X11,
    Windows 11 setup/desktop, and Custom/OpenCore guests** from frame zero—even
    when no guest agent is installed or running.
- Interactive input from `browser/machine_tab.rs`:
  - **Pointer:** absolute coordinates mapped through `ObjectFit::Contain`
    letterbox bounds to guest framebuffer pixels (using QEMU `usb-tablet` so
    there is no pointer grab or cursor drift). Supports left/middle/right
    buttons, drag, double-click, and vertical/horizontal wheel scrolling.
  - **Keyboard:** uses `QEMU Extended Key Event` (XT scancodes) so modifiers,
    non-US layouts, and shortcuts reach Linux, Windows, and macOS/custom guests
    accurately. Host app shortcuts stay Sheprd's by default; an explicit
    **Capture keys** toggle on the tab bar forwards system/WM keys to the VM
    when desired.
  - **Clipboard:** optional bidirectional text clipboard sync (`ClientCutText`
    / `ServerCutText`, bounded size).

### Phase 4 optional upgrade: QEMU `-display dbus` + `virgl` 3D

- Once the RFB path is solid, evaluate QEMU's `-display dbus` over a private
  peer-to-peer Unix socket using `zbus` (already in the workspace for
  `sheprd-nearby`) to support `virtio-vga-gl` (`virgl`) hardware-accelerated 3D
  and DMA-BUF / shared-memory scanouts for Linux guests.

## Guest agent transport and multi-OS agents

Keep the framed, bounded JSON wire protocol in
`crates/sheprd-gpui/src/machine/agent/wire.rs` unchanged (4-byte big-endian
length prefix, max 1 MiB request / 16 MiB reply, `hello` / `exec` /
`screenshot` / `click` / `type` / `key`).

### Why `virtio-serial` is the Linux default (not `AF_VSOCK`)

On standard Ubuntu/Fedora/Arch desktop installations, `uaccess` grants the
logged-in user read/write access to `/dev/kvm`, **not** `/dev/vhost-vsock`
(which stays `root:kvm 0660`). Relying on `AF_VSOCK` would break out-of-the-box
agent support for normal users.

- **Default (`AgentTransport::VirtioSerial`):**
  - QEMU attaches `-device virtio-serial-pci -chardev socket,id=sheprd-agent,path=<runtime>/agent.sock,server=on,wait=off -device virtserialport,chardev=sheprd-agent,name=org.sheprd.agent.0`.
  - Requires zero elevated permissions and works identically in Linux
    (`/dev/virtio-ports/org.sheprd.agent.0`) and Windows
    (`\\.\Global\org.sheprd.agent.0` via `virtio-win` `vioserial`).
  - Because a virtio-serial port is a single byte stream rather than
    multi-connection sockets, the host backend holds a serialized connection
    guard (one framed request/reply at a time, with reconnect on EOF/restart)
    behind `vm::connect_agent` / `AgentStream`, keeping `machine/agent.rs`
    clean and race-free.
- **Optional (`AgentTransport::Vsock`):** used if explicitly selected and
  `/dev/vhost-vsock` is writable.
- **Custom fallback (`AgentTransport::Tcp { guest_port }`):** for Custom/BYO
  guests that lack a virtio-serial driver (e.g., BSD or user-configured
  OpenCore macOS running `macos/sheprd-machine-agent` over TCP), QEMU binds a
  localhost-only ephemeral port (`hostfwd=tcp:127.0.0.1:<ephemeral>-:<guest_port>`)
  authenticated with a per-boot random token or local loopback isolation.

### Guest agent implementations

1. **Linux guest agent (`linux/sheprd-machine-agent/`):**
   - Already implemented for `AF_VSOCK` + Wayland (`grim` / `wtype` / Sway).
   - Add a `virtio-serial` stream mode alongside `AF_VSOCK` (auto-detected if
     `/dev/virtio-ports/org.sheprd.agent.0` exists).
   - Support both **`labwc`** (conventional stacking Wayland compositor,
     recommended default for desktop UX) and **`sway`** (tiling) via
     `wlr-screencopy` (`grim`), `wlr-virtual-pointer` (`ydotool` or a tiny
     Wayland virtual-pointer helper), and `wtype`.
2. **Windows guest agent (`windows/sheprd-machine-agent/`):**
   - Small standalone Rust binary (`x86_64-pc-windows-msvc`, zero external
     runtime) installed inside the guest and launched in the interactive user
     session.
   - Speaks the exact same framed JSON protocol over
     `\\.\Global\org.sheprd.agent.0`:
     - `hello`: reports screen resolution, DPI scale, and `AgentCapabilities`.
     - `exec`: spawns child processes in a Windows Job Object so timeouts
       cleanly terminate the entire process tree; tails bounded stdout/stderr.
     - `screenshot`: DXGI Desktop Duplication (fallback GDI `BitBlt`) → PNG
       with dimension bounds checks.
     - `click` / `type` / `key`: Win32 `SendInput` (Unicode `KEYEVENTF_UNICODE`
       for text, virtual keys + scan codes for portable key names/modifiers,
       guaranteed modifier release on error/exit).

## Guest provisioning and Bring-Your-Own Custom VMs

### Disk storage and fast cloning on Linux

- Keep sparse raw (`disk.img`) as the default format (reusing
  `machine/install/qcow2.rs` and `store.rs` `disk_bytes()`), with optional
  `qcow2` support for Custom VMs.
- Update `machine/image.rs` cloning on Linux so `clone_as` uses `copy_file_range`
  / `FICLONE` reflinks automatically on btrfs/XFS and sparse-hole-preserving
  copies (`SEEK_DATA` / `SEEK_HOLE`) on ext4—preventing 16–64 GiB sparse disks
  from inflating into full physical copies.

### 1. Linux desktop VMs (`--os linux`)

- Extend `machine/install/linux.rs` with host-architecture catalog entries:
  - `ubuntu-wayland` on `x86_64`: pinned Ubuntu 24.04.5 LTS `amd64` cloud
    image with SHA-256 checksum.
  - `ubuntu-wayland` on `arm64`: existing pinned Ubuntu 24.04.5 LTS `arm64`
    cloud image.
- Unattended provisioning via existing pure-Rust NoCloud `seed.iso`:
  - Two-stage cloud-init (`growpart`/`resize2fs` + GRUB zero-timeout +
    `fsck.repair=yes` → clean reboot → `apt-get` desktop packages, fonts
    including `fonts-noto-cjk` and `fonts-noto-color-emoji`, browser,
    terminal, and `sheprd-machine-agent`).
  - Image clones write a fresh clone `seed.iso` regenerating `/etc/machine-id`,
    SSH host keys, and hostname automatically.

### 2. Windows 11 desktop VMs (`--os windows`)

- User provides their own Windows 11 ISO (`--iso /path/to/Win11.iso` or file
  picker in Settings).
- Sheprd stages the machine atomically in `.install-*`:
  - Copies `OVMF_VARS_4M.ms.fd` into `efi-vars.bin` and initializes `swtpm/`
    TPM 2.0 state.
  - Creates a sparse 64 GiB `disk.img`.
  - Downloads and SHA-256-verifies a pinned `virtio-win` driver ISO (cached in
    `machine-downloads/`, or accepts `--virtio-iso`).
  - Optionally generates a pure-Rust helper ISO (`seed.iso`) containing
    `autounattend.xml` (loads `viostor`, `NetKVM`, `vioserial`, `viogpudo`
    drivers automatically, creates a local dev user, skips OOBE network trap,
    and installs `sheprd-machine-agent.exe` into the user session). An
    **Interactive install** option omits `autounattend.xml` so the user can
    step through Windows Setup manually in the tab.
- Saving a finished Windows VM as an image (`sheprd machine image save`) lets
  new Windows VMs clone in seconds with fresh MAC addresses and SMBIOS UUIDs.

### 3. Bring-Your-Own / Custom QEMU VMs (`--os custom`)

Gives power users full flexibility to run any OS QEMU supports (FreeBSD,
NixOS, Haiku, custom Linux/Windows builds, or user-supplied OpenCore setups)
without shipping proprietary assets in Sheprd.

- Created via `sheprd machine create <name> --os custom [--iso <path>] [--disk <path>]`
  or **Settings → Virtual Machines → New → Custom QEMU**.
- Writes `guest.json` (`os: "custom"`, `boot.kind: "linux_kvm"`,
  `profile: "custom"`) and a documented, editable **`qemu.json`** inside the
  machine's folder:

```json
{
  "version": 1,
  "arch": "x86_64",
  "machine": "q35",
  "machine_opts": ["accel=kvm"],
  "cpu": "host",
  "firmware": {
    "code": "/usr/share/OVMF/OVMF_CODE_4M.fd",
    "vars": "efi-vars.bin"
  },
  "drives": [
    { "file": "disk.img", "format": "raw", "interface": "virtio", "media": "disk", "readonly": false }
  ],
  "network": "virtio",
  "display": "virtio-vga",
  "input": "usb-tablet",
  "tpm": false,
  "agent": { "kind": "virtio_serial" },
  "extra_args": []
}
```

- **What users can customize themselves:**
  - Any drive layout (e.g., an extra OpenCore EFI `.img`/`.qcow2` drive,
    `sata`/`nvme`/`ide`/`usb` interfaces, install ISOs).
  - CPU model & flags (e.g., `Penryn`, `Haswell`, custom feature flags),
    machine type (`q35`, `pc`, `virt`), NIC model (`virtio`, `vmxnet3`,
    `e1000-82545em`, `none`), display adapter (`virtio-vga`, `virtio-gpu`,
    `vmware-svga`, `std`), firmware files, and `extra_args` (such as custom
    SMBIOS/device flags).
  - Agent transport (`virtio_serial`, `vsock`, `tcp` with `guest_port`, or
    `none`).
- **What Sheprd always owns and enforces:**
  - Sheprd always appends its own `-qmp unix:<qmp.sock>` and
    `-vnc unix:<display.sock>` so the tab display and lifecycle controls work
    uniformly.
  - **Security guardrails on `qemu.json`:**
    - `qemu.json` is strictly local—never writable via remote `--host` lending
      or agent control-socket commands.
    - `args.rs` rejects `extra_args` entries that could execute arbitrary host
      commands or hijack Sheprd sockets (e.g., `-chardev exec`, `-chardev pipe`,
      `-netdev ...,script=`, `-netdev ...,downscript=`, `-qmp`, `-vnc`,
      `-display`, `-monitor`, `-daemonize`, `-pidfile`, `-runas`, `-chroot`).
    - Settings clearly marks Custom VMs with a subtle badge and an **Open
      folder** button so the user can inspect/edit `qemu.json` directly.

## Capacity, lifecycle, and app quit (no 2-VM cap)

### Resource-based capacity on Linux

- Replace `Limits::host()`'s `NSProcessInfo` call in `machine/settings.rs`
  with a cross-platform helper (`sysinfo` on Linux, `NSProcessInfo` on macOS).
- Guest-aware minimums: 2 vCPU / 2 GiB RAM for Linux, 2 vCPU / 4 GiB RAM for
  Windows and macOS, reserving `HOST_MEMORY_GIB = 4` GiB for the host OS and
  Sheprd itself.
- **Admission policy on Linux KVM:**
  - No hardcoded 2-VM limit.
  - Compute available capacity from remaining host RAM budget (total host RAM
    minus `HOST_MEMORY_GIB` minus memory allocated to currently active VMs)
    and optional user setting `[machine] max_active` (unset = resource-bounded
    up to a sane safety ceiling derived from RAM).
  - `machine/lend.rs` counts external `qemu-system-*` processes on Linux via
    `sysinfo` (and skips macOS-only Tart checks) so capacity reporting and
    remote lending stay accurate alongside externally started VMs.

### Lifecycle and app quit on Linux

- Split `machine/quit.rs` into shared state machine (`step()`, timeouts) +
  `quit/macos.rs` (existing AppKit delegate hook) and `quit/linux.rs`:
  - Register a GPUI `cx.on_app_quit` handler that triggers capability-driven
    save or graceful ACPI shutdown (`system_powerdown` via QMP) for all live
    VMs, waiting up to `SHUTDOWN_GRACE` (15 s) before QMP `quit` / `SIGKILL`
    so app exit never hangs.
  - Closing a machine's tab continues to leave the VM running (shown in the
    status bar, matching macOS).
  - QEMU and `swtpm` children set `PR_SET_PDEATHSIG(SIGTERM)` so an abnormal
    Sheprd exit still tears down guest processes cleanly.

## User experience, CLI, and remote integration

- **UI naming:** Rename user-facing "Virtual Macs" to **"Virtual Machines"**
  in Settings, command palette, menus, and status bar (preserving existing
  config keys and wire fields for compatibility).
- **Settings → Virtual Machines on Linux:**
  - Preflight banner when KVM, QEMU, OVMF, or `swtpm` (for Windows) is missing,
    with exact distro install instructions.
  - Create flow with OS tabs/picker: **Linux Desktop**, **Windows 11**,
    **Custom QEMU**.
  - Per-machine row showing OS badge, arch, image/profile, live state, CPU /
    RAM / Display controls, Open / Suspend or Shut Down / Save Image / Delete
    (with confirmation), and **Open folder** for Custom VMs.
  - Saved Images section working identically on Linux and macOS.
- **CLI (`sheprd machine`):**
  - Enable all subcommands on Linux (`list`, `open`, `start`, `suspend`,
    `delete`, `set`, `create`/`new`, `claim`, `release`, `agent`, `exec`,
    `screenshot`, `click`, `type`, `key`, `image list|save|delete`, `--host`).
  - Example commands:
    ```sh
    sheprd machine create ubuntu-dev --os linux --image ubuntu-wayland
    sheprd machine create win11-test --os windows --iso ~/Downloads/Win11.iso
    sheprd machine create my-custom --os custom
    sheprd machine open ubuntu-dev
    sheprd machine exec ubuntu-dev -- uname -a
    sheprd machine screenshot ubuntu-dev /tmp/screen.png
    ```
  - Update `docs/cli.md`, `crates/sheprd-gpui/README.md`, and the managed
    agent skill (`skills/herdr-gpui-browser/SKILL.md`) in the same changes
    that expose each CLI action.
- **Remote lending & watching (`--host`):**
  - Linux hosts can both **borrow** macOS/Linux/Windows VMs from Macs or other
    Linux machines (via existing `remote_machine_tab.rs`) and **lend** their
    own Linux/Windows VMs to macOS, Linux, or Windows peers via `machine lend`
    (Custom VMs can be excluded from lending by default or opt-in).

## Phased delivery and acceptance gates

### Phase 0 — Feasibility spike (Linux KVM + RFB in GPUI)

Validate the critical technical assumptions on this Linux `x86_64` host before
committing to production wiring:

- Boot pinned Ubuntu 24.04.5 `x86_64` with `qemu-system-x86_64` + KVM + OVMF
  + `virtio-vga` + `usb-tablet` + `-vnc unix:` + `virtio-serial`.
- Measure cold-boot time to Wayland desktop (`labwc` vs `sway`), host RSS/CPU
  at idle and 60 Hz scrolling, RFB frame decode/upload latency in GPUI, pointer
  coordinate accuracy, `QEMU Extended Key Event` scancode mapping, and
  `sheprd-machine-agent` reliability over `/dev/virtio-ports/org.sheprd.agent.0`.
- Verify `swtpm` + `OVMF_CODE_4M.secboot.fd` + `OVMF_VARS_4M.ms.fd` boot path.

**Gate:** confirm smooth interactive desktop rendering, accurate pointer/key
input, zero-root operation with `vsock:no`, and clean ACPI shutdown under 2 s.

### Phase 1 — Backend refactor, Linux KVM backend, GPUI display, & Linux desktop VMs

- Extract the host backend boundary in `machine/backend.rs` and `machine/quit.rs`
  without regressing macOS behavior.
- Lift `#[cfg(target_os = "macos")]` gates across `machine/`,
  `browser/machine_tab.rs`, `control/server/tabs/machines*.rs`, and
  `settings_window/pages/machines.rs` to `any(target_os = "macos", target_os = "linux")`.
- Implement `backend/kvm/{mod,probe,args,qmp,process,rfb}.rs` and the GPUI
  framebuffer/input tab renderer.
- Add `x86_64` Ubuntu Wayland catalog entry, `virtio-serial` transport in
  `agent.rs` and `linux/sheprd-machine-agent/`, sparse/reflink cloning in
  `image.rs`, and resource-based capacity (removing the 2-VM cap on Linux).
- Enable Settings UI, status bar badge, and CLI on Linux.

**Gate:** on Linux, create, boot, interactively use (mouse/keyboard), run
`exec`/`screenshot`/`click`/`type`/`key`, save image, clone, run 3+ Linux VMs
simultaneously (proving no 2-VM cap), and quit/reopen cleanly; macOS builds
and existing machine tests remain green.

### Phase 2 — Bring-Your-Own / Custom QEMU VMs (`--os custom`)

- Add `GuestOs::Custom`, `KvmProfile::Custom`, `qemu.json` schema + strict
  validator, TCP agent transport fallback (`AgentTransport::Tcp`), Settings
  creation + **Open folder** UI, CLI flags, and neutral user documentation
  explaining how to configure custom disks, firmware, devices, and optional
  guest agents.

**Gate:** boot a custom EFI/ISO/disk VM configured via `qemu.json` inside a
Sheprd tab with full display/input/QMP controls; unit tests prove unsafe QEMU
flags (`-chardev exec`, host scripts, socket overrides) are rejected and remote
lending cannot edit `qemu.json`.

### Phase 3 — Windows 11 desktop VMs (`--os windows`)

- Add `GuestOs::Windows`, `backend/kvm/swtpm.rs`, OVMF Secure Boot wiring,
  `virtio-win` pinned download/checksum verification, pure-Rust
  `autounattend.xml` helper ISO generator (plus interactive install toggle),
  and `windows/sheprd-machine-agent/` (`vioserial` transport).
- Wire Settings Windows creation flow (ISO picker, `swtpm` preflight check),
  CLI `--os windows --iso ...`, and image save/clone.

**Gate:** install and boot Windows 11 inside a Sheprd tab with Secure Boot +
TPM 2.0, interact via mouse/keyboard, run `machine exec`, `screenshot`,
`click`, `type`, `key` via the Windows agent over `vioserial`, save as an
image, and clone a second Windows VM.

### Phase 4 — Polish, save/restore, dynamic resize, & optional 3D

- Implement and test QMP VM state save/restore (`suspend`/`resume`) for Linux
  (and evaluate Windows + `swtpm` state consistency); only set
  `save_restore: true` where restore is proven reliable across restarts.
- Enable `Display::Fit` live tab resize via RFB `ExtendedDesktopSize` +
  `virtio-gpu` output reconfiguration.
- Add bounded host/guest clipboard sync.
- Evaluate optional QEMU `-display dbus` + `virtio-vga-gl` (`virgl`) 3D
  acceleration for Linux guests.

**Gate:** suspend/resume preserves running desktop apps without disk or clock
corruption; tab resize updates guest resolution smoothly without coordinate
drift.

## Likely code areas

| Concern | Files to add or evolve |
| --- | --- |
| Protocol types & capacity | `crates/sheprd-control-protocol/src/protocol/tabs.rs`, `tabs/machine.rs` |
| Shared machine domain & metadata | `crates/sheprd-gpui/src/machine.rs`, `metadata.rs`, `configuration.rs`, `settings.rs`, `store.rs`, `image.rs`, `vm.rs`, `lend.rs` |
| Host VM backend boundary | `crates/sheprd-gpui/src/machine/backend.rs`, `backend/apple.rs`, new `backend/kvm/{mod,probe,args,qmp,process,rfb,swtpm}.rs` |
| Quit orchestration | `crates/sheprd-gpui/src/machine/quit.rs` (split into `quit/macos.rs` + `quit/linux.rs`) |
| Guest provisioning & custom schema | `crates/sheprd-gpui/src/machine/install.rs`, `install/linux.rs`, `install/seed.rs`, new `install/windows.rs`, new `install/custom.rs` |
| Host & guest agents | `crates/sheprd-gpui/src/machine/agent.rs`, `linux/sheprd-machine-agent/{agent.py,wayland.py}`, new `windows/sheprd-machine-agent/` |
| Interactive GPUI machine tab | `crates/sheprd-gpui/src/browser/machine_tab.rs`, new `browser/machine_display.rs` (framebuffer + input) |
| Control server & CLI | `crates/sheprd-gpui/src/control/server/tabs/machines.rs`, `machine_agent.rs`, `machine_claims.rs`, `cli/control/tabs.rs` |
| Settings UI & i18n | `crates/sheprd-gpui/src/settings_window/pages/machines.rs`, `machines/{create,images}.rs`, `settings_window/section.rs`, `locales/` |
| Docs & agent skill | `docs/cli.md`, `crates/sheprd-gpui/README.md`, `skills/herdr-gpui-browser/SKILL.md` |

## Verification plan

- **Unit tests (always run in CI, < 10 s):**
  - `GuestOs` (`linux`/`macos`/`windows`/`custom`), `BootMetadata::LinuxKvm`,
    and `MachineCapacity::with_limit` serde round-trips and legacy fallback.
  - `backend/kvm/args.rs`: deterministic QEMU argv generation for Linux,
    Windows (Secure Boot + `swtpm`), and Custom profiles; rejection of unsafe
    `extra_args` and path traversal outside allowed roots.
  - `backend/kvm/qmp.rs`: framed QMP greeting, command/response matching,
    async event dispatch, and bounded line length against a mock Unix socket.
  - `backend/kvm/rfb.rs`: RFB handshake, `Raw`/`CopyRect`/`DesktopSize`
    decoding, framebuffer bounds clamping, and pointer/key event encoding
    against an in-process mock RFB server.
  - `machine/settings.rs` & `machine/lend.rs`: Linux host RAM/CPU limit
    calculation, multi-VM (> 2) admission, and external QEMU accounting.
  - `machine/image.rs`: sparse/reflink cloning, atomic staging, and clone
    `seed.iso` regeneration.
  - `linux/sheprd-machine-agent/test_agent.py`: virtio-serial stream transport
    tests alongside existing vsock tests.
  - `just check-file-size` ensuring every modified/new file stays under 1,000
    lines, plus `git diff --check`.
- **Opt-in live VM tests (explicitly selected image/ISO, isolated sandbox):**
  - Boot a real Ubuntu `x86_64` VM on Linux KVM, verify RFB non-blank desktop
    frames, click/type/key round-trip via `sheprd-machine-agent`, concurrent
    3-VM launch, image save/clone, and clean shutdown with zero leaked QEMU or
    `swtpm` processes.
  - Boot a custom `qemu.json` VM and a Windows 11 ISO VM in opt-in QA runs.
