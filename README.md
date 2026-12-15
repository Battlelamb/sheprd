<p align="center">
  <img src="assets/icons/sheprd-icon-badge.png" alt="Sheprd app icon with a notification badge" width="96" height="96">
</p>

<h1 align="center">Sheprd</h1>

<p align="center">
  <a href="https://github.com/sheprd-labs/sheprd/actions/workflows/ci.yml"><img src="https://github.com/sheprd-labs/sheprd/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://discord.gg/GE4JRp8kaX"><img src="https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white" alt="Join the Sheprd Discord"></a>
</p>

<p align="center">
  <a href="https://sheprd.org">Website</a> ·
  <a href="#install">Install</a> ·
  <a href="https://sheprd.org/docs/">Docs</a> ·
  <a href="https://github.com/sheprd-labs/sheprd/releases">Releases</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

Sheprd is a native desktop app for running coding agents side by side, locally
or on remote machines. Give Claude Code and Codex separate Git worktrees, see
who needs an answer, and review their changes without leaving the app. Pick up
the same chats and terminals on your phone.

![Sheprd’s Warrior demo showing Claude adding login rate limits beside a terminal with nine passing tests, with projects across eight hosts in the sidebar](docs/screenshots/readme/warrior.webp)

**Try it without connecting an account.** Choose **Help → Try the Demo** or run
`sheprd --demo --preset warrior` for the eight-host setup above.
[Demo mode](docs/cli.md#demo) uses simulated projects, agents, and terminals
in a separate profile. **Exit Demo** closes it and leaves your sessions alone.

## Install

| Platform | Get Sheprd |
| --- | --- |
| macOS | `brew install sheprd-labs/tap/sheprd` |
| Linux | `curl -fsSL https://sheprd.org/install.sh \| sh` |
| Windows (PowerShell) | `irm https://sheprd.org/install.ps1 \| iex` |
| Nix | `nix run github:sheprd-labs/sheprd` |
| iPhone and iPad | [TestFlight](https://sheprd.org/testflight/) · [App Store](https://sheprd.org/ios/) |
| Android | [Google Play closed beta](https://sheprd.org/android/) |

Desktop releases include herdr-core for local terminals. Closing Sheprd leaves
those terminals running. You can also use existing Herdr 1 sessions or
[choose tmux](website/docs/terminals.md#choosing-a-terminal-backend).
See the [install guide](website/docs/install.md) for requirements and manual downloads.

## From a task to a pull request

- **Start in a worktree.** Open a repository with `sheprd open .` and choose
  **File → New Worktree**. Each [worktree](website/docs/worktrees.md) has its own
  files, so one agent can fix a bug while another builds a feature.
- **Follow the work.** Run an installed agent in a terminal or open a
  [native chat](website/docs/chat.md). Watch tool calls, queue a follow-up or
  steer a supported agent mid-turn. Switch agents in the same conversation
  for a second opinion.
- **Review the result.** Open **Review Changes**, click beside a line to leave
  a note, then send all your notes to the agent at once. Use [checkpoints](website/docs/review.md#checkpoints)
  to restore an earlier turn. Track checks and review requests across
  repositories in **Pull Requests**.

![Eight linked worktrees under acme-api, with the rate-limits branch selected and two numbered review notes beside the login and test diffs](docs/screenshots/readme/worktrees.webp)

[Quick start](website/docs/quick-start.md) · [Review and Git](website/docs/review.md) ·
[SSH hosts](website/docs/ssh-hosts.md) · [Virtual machines](docs/cli.md#working-inside-a-virtual-mac) ·
[CLI and MCP](docs/cli.md) · [App updates](docs/updating.md)

## Pick up on your phone or tablet

<p align="center">
  <img src="website/site/assets/shots/iphone-question.webp" width="26%" alt="iPhone asking whether the agent may push a branch">
  <img src="website/site/assets/shots/ipad-chat.webp" width="43%" alt="iPad showing a chat inbox beside an agent’s response and tests">
  <img src="website/site/assets/shots/android-github.webp" width="25%" alt="Android showing pull requests filtered by review status">
</p>

Enable **Settings → Remote control** on your computer and [pair your device](website/docs/remote-control.md).
The agent and checkout stay on the computer.

- **Keep up with agents.** Share a bug report or screenshot to start a task.
  [Snooze a busy chat](docs/mobile-inbox.md) until later. A question brings it back early.
- **Edit and review.** On supported macOS and Linux hosts, [edit a file or ask
  about selected lines](docs/mobile-worktree-files.md). [Stage and commit](docs/mobile-git.md)
  from your phone. Pushing and opening PRs require the host to opt in.
- **Watch a device test.** With desktop approval, [watch an iOS Simulator or
  Android Emulator](docs/mobile-devices.md) while an agent works.

<details>
<summary>More workflows across agents and machines</summary>

Some features require recent builds. See [platform support](website/docs/platforms.md).

| When you want to… | Try |
| --- | --- |
| Move a task to another computer | On macOS and Linux, use [Smart Dispatch](website/docs/teleport.md#smart-dispatch) to find capacity or [Teleport](website/docs/teleport.md#teleport) a worktree with its unpushed commits and local changes. |
| Find the session behind a change | Search [Traces](docs/traces.md) by branch, model or computer, then read the prompts, tool calls and results. Resume earlier Claude or Codex sessions from [chat](website/docs/chat.md#resuming-an-earlier-session). |
| Leave context for the next agent | Save a build command or decision with `sheprd memory add`. [Repository memory](docs/cli.md#worktrees-and-agents) is shared across worktrees. |
| Show a teammate what happened | Preview the conversation, then share a read-only live link or a snapshot that stays fixed while you keep working. |
| See where your budget went | Check [plan limits and reset times](website/docs/usage.md), compare token counts and estimated costs, or export a Replay from **Usage → You** on mobile. |
| Point out a UI bug | [Annotate a browser tab](website/docs/browser.md#annotating-a-page) and send the selected elements and notes to the agent. |
| Give an agent a separate Mac | Run commands, capture screenshots and interact with a [virtual Mac](docs/cli.md#working-inside-a-virtual-mac) on a supported Mac host. |
| Keep a build in sight | Run `sheprd chat rail run --name Tests -- cargo test` inside a chat to show [live results beside the conversation](docs/cli.md#panels-in-a-chats-right-sidebar). |
| Extend Sheprd | Schedule [automations](docs/automations.md), add UI with [Luau mods](docs/mods.md), or enable [MCP](docs/cli.md#mcp) for external clients. |

</details>

## From source

Follow the [setup instructions](CONTRIBUTING.md#setup) for your platform,
then run `just run` from the repository root. See
[the crate map](docs/crate-map.md) for the Rust and GPUI architecture.

### Linux builds

On Ubuntu 24.04 or openSUSE Tumbleweed, run `bash scripts/install-linux-deps.sh`
before building. At runtime you need a [Vulkan driver](website/docs/install.md#vulkan-driver),
ALSA for audio, and `wl-paste` (Wayland) or `xclip` (X11) for terminal paste.

## License

[Apache-2.0](LICENSE) · [Notices](NOTICE) · [Protocol attribution](crates/sheprd-protocol/NOTICE.md)
