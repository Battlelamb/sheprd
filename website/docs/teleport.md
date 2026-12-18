---
title: Work across machines
blurb: Move panes and worktrees, pick an idle host, fan out.
status: shipped
platforms: macOS, Linux
---

# Work across machines

When you have more than one machine connected, Sheprd can move work between them and choose where new work goes. This page covers moving one pane to another device, Teleport for a whole worktree, Smart Dispatch, and fan-out across hosts.

> **macOS and Linux clients.** Pane moves to other devices, Teleport, Smart Dispatch, and fan-out run scripts on your computer, so they are not available from a Windows client. They reach your local Herdr session, saved [SSH hosts](ssh-hosts.md), and some [cloud machines](cloud.md); not a custom socket, a WSL distribution, or a development (`--dev`) session.

## Moving a pane to another device

Right-click a pane, or an agent's row in the sidebar, and choose **Move to…**. After the other tabs and workspaces, the list shows each other connected device that has the pane's repository open, with two choices:

- **DEVICE › New Worktree** copies the pane's work into a new worktree there.
- **DEVICE › SPACE** copies it into that device's existing space of the repository.

The two devices must share a Git remote; a repository matching only by name is refused. The review lists the branch, the unpushed commits and changed files, and what the pane will run there. Press Enter to start the move.

The checkout's commits and its staged, unstaged, and untracked changes go with the pane. A space takes them only if nothing there would be overwritten: its checkout must have no uncommitted changes and be at the pane's commit, or behind it on the same branch. The pane then runs in a new tab there. A supported agent's session moves and resumes; another program starts again with the same arguments, in the same subdirectory. The work is copied, so the checkout here keeps its changes and the other panes keep running. The pane here closes only once it runs on the other device, and the window follows it.

A working agent is still writing its session, so it moves only once it is idle or waiting.

### Agent session only

Outside a Git repository, **DEVICE › Agent Session Only** moves a supported agent's session into a new workspace on that device, with no files copied. Its folder maps relative to home: `~/notes` here becomes `~/notes` there, and that folder must already exist. The same agent must be installed there.

## Teleport

Right-click a linked worktree and choose **Teleport...** to move it to another connected host. It takes:

- its branch and commits,
- staged, unstaged, and untracked changes, binary files included,
- tabs and splits, with their custom labels,
- the programs running in them, started again with their arguments,
- agent sessions, resumed with their full history.

Herdr 2 and tmux tabs in the worktree's workspace move too, after its Herdr tabs and with their splits. Each keeps its own backend where the destination runs it: a Herdr 2 tab runs in the destination's Herdr 2 when it has `herdr-core`, and a tmux tab in its tmux when it has `tmux`. Otherwise a tab runs in the backend chosen in **Settings > Tabs** for new terminals, when that is Herdr 2 or tmux and the destination has it, and in the destination's Herdr after that. With Herdr 2 or tmux chosen, the Herdr tabs move into it as well, without their labels, and the workspace there keeps one Herdr shell tab. The review marks each tab that will run in Herdr 2 or tmux. A tab of more than 16 panes stays in Herdr.

Herdr 2 reports an agent's session through Sheprd's session reporter for that agent, installed on that host with `sheprd-acp session-install AGENT`; Claude Code needs none, since Sheprd reads its own record of the running process (`~/.claude/sessions/<pid>.json`, checked against the process's start time). tmux reports no agent state, so in a tmux tab only Claude Code's record can say which session runs and that it is idle. Other agents in a tmux tab write a handoff note and start again with it, and a session coming from elsewhere resumes in a destination tmux tab only for Claude Code: the others start with a handoff note there, since nothing could confirm their resume.

A workspace Sheprd keeps for Herdr 2 or tmux, with no Herdr workspace behind it, teleports the same way, on this computer or on an SSH host or cloud device. Work lands in such a workspace on a host where new workspaces use Herdr 2 or tmux (that setting is on, or Herdr is not installed there): Sheprd adds the worktree with Git under `~/.herdr/worktrees/<repository>/<branch>`, where Herdr would, and opens every tab in Herdr 2 or tmux. A tab of more than 16 panes cannot open there, and the review says so.

Ignored files stay behind unless you select them during review. Submodule contents, environment variables, shell history, background jobs, and unsaved editor buffers stay behind.

Teleport works on the local session, saved SSH hosts, and Coder, Daytona, and Railway cloud devices, in either direction. It does not create a cloud machine or install Herdr.

### Steps

1. **Choose a host.** Every other enabled host is listed, connected or not. Sheprd then finds where the worktree goes there: a checkout it once left, else the repository if it is open there, matched by Git remote. If several open projects match, choose one by its Git directory. If none match, it opens a checkout at the same place under the home directory (`~/code/app`), clones from `origin`, or, when that host cannot reach `origin`, copies the repository from this machine.
2. **Review.** The dialog lists the branch, unpushed commits, changed and untracked files, and what each pane becomes. The destination's branch must be absent or behind this one, and not checked out there.
3. **Teleport.** Closing the dialog does not stop a move in progress; its result arrives as a flash, and success switches to the new workspace on the destination.

From the command line, `sheprd teleport --to HOST` opens the dialog for your linked worktree, reviewing that host. Click the confirmation button in the app or press F6 followed by Enter.

### Bring local configuration

In **Review**, click **Choose ignored files to copy…** and tick individual files such as `.env` or `config/master.key`. The list starts unchecked. Check the destination before sharing secrets. **Change host** clears the selection. When the project needs cloning or copying, **Add project and teleport** does both in one move.

With the keyboard, use ↑ or ↓ to highlight **Choose ignored files to copy…** and press Space to scan. Use the arrows to move between files and Space to check or uncheck each one. Press F6 to focus the confirmation button, then Enter to start the move. Backspace returns to the host list and clears your choices.

The optional picker needs Python 3 on both hosts. It lists up to 64 regular files, up to 1 MiB each and 8 MiB selected in total. Whole ignored directories such as `node_modules/`, symlinks, hard links, and the root `.envrc` are excluded.

Selected files are copied privately into the destination worktree before programs restart. They must still be ignored on both hosts. Existing files are never replaced, including when teleporting back. Leave those files unchecked. If a copy fails, the source keeps running, but the destination worktree may already exist.

### Agent sessions

The table below lists the agents whose sessions move. Herdr reports each
session itself; Herdr 2 needs the agent's session reporter on that host, except
for Claude Code; tmux reports only Claude Code's (see above). An agent whose
session is not reported hands off instead. A handoff is not conversation
continuity: the source keeps running until the destination shows the very
session resumed, and a session that does not resume there fails the move and
leaves the source as it was, rather than starting the agent afresh.

| Agent | Resumed with |
| --- | --- |
| Claude Code | `claude --resume <id>` |
| Codex | `codex resume <id>` |
| opencode | `opencode --session <id>` |
| pi, omp | `pi --session <file>`, `omp --resume=<file>` |
| GitHub Copilot CLI | `copilot --resume=<id>` |
| Letta Code | `letta --conversation <id>` (conversations stay on the Letta server, which the destination must be signed in to) |

Model and permission flags from the original command line are kept, except for Letta; initial prompts are dropped. An agent the destination lacks, or one with no reported session, is first asked to write a handoff note to `.herdr/teleport/handoff-N.md`. The same agent, or else the first installed of Claude Code, Codex, opencode, and pi, then starts there with that note.

### GitHub access on the destination

When `origin` is on GitHub and the destination cannot reach it by itself, the review says so and the move lends it this machine's `gh auth token`. The token is stored in the repository's Git directory, `.git/herdr/github-token` (mode 600), never in the working tree or a commit. If `gh` is not signed in here, the review warns that pull and push will not work there.

### After the move, and back

Once the destination is ready, the source workspace's programs stop: its tabs are replaced by one idle `teleported` shell tab, its Herdr 2 and tmux terminals end and their tabs close, and the checkout stays. The row gets a teleport icon, and its menu offers **Go to teleported copy** and **Clear teleported mark**. The copy on the destination offers **Teleport back**. Before work returns, the original checkout's current state is saved to `refs/herdr-teleport/backup/...`.

## Smart Dispatch

When more than one host is connected, the **New worktree** dialog and the **New workspace** dialog for a Git checkout offer a host for the new checkout. The three hosts with the most room are tiles, best first; every other host opens from the **Other** field. The host the window shows stays chosen until you pick another, so Enter still creates where it always did.

Hosts rank by spare cores: cores less the 5 minute load average. Each agent working there, in a Herdr pane or in a Herdr 2 terminal on a host whose Herdr 2 tabs the window has open, takes half a core off, a host that would have to clone the repository first takes one, memory above 90% halves its room, and recent checkouts of the same repository on a host add a little. The tiles stop moving after a few seconds so they do not shift under the pointer.

Choosing another host creates the checkout there through the same steps as Teleport: the repository is found, opened, or cloned, and the base commit is sent only when that host lacks it. The window switches to the new workspace when it is ready, and the repository's setup script asks for trust as a local creation does.

A host takes new work in Herdr 2 or tmux while Sheprd keeps its workspaces: this computer when its new workspaces use Herdr 2 or tmux (**Settings > Tabs**, or no Herdr 1 installed), even when no Herdr 1 runs here, and an SSH, cloud or WSL host whose `herdr-core` the window is connected to, with Herdr 1 unavailable there or new terminals set to Herdr 2 or tmux. Git creates the checkout, in the folder Herdr 1 would use, and the window opens it as a workspace it keeps on that host, with the backend chosen in the dialog. A worktree left unnamed gets a generated branch name. Such a host is ranked with the others, by its own Herdr 2 agents, and a checkout sent to it runs the repository's setup script in a new tab, as a local creation does. There is no silent fallback: a host that takes work this way never gets it in Herdr 1.

### New machines from the dialog

Once you have a container, Daytona sandbox, sprite, or OpenSandbox device, the dialogs also offer a **New container**, **New sprite**, or **New sandbox** tile, even with one host connected. A container or Daytona sandbox starts from the repository's [sandbox image](cloud.md#sandbox-images) when it has one. The new machine is saved as a device, gets Herdr, and runs the [cloud setup script](cloud.md#setup-scripts-for-new-machines).

## Fan-out

Fan-out runs one prompt across several agents, each in its own worktree, so you can compare the results, keep one, and remove the rest. Open it with `sheprd fan-out PROMPT [--agent KIND[:N]]...`, which prefills the dialog; you start it there.

**Spread agents across hosts** sends each lane to the host with the most room left. Each lane's host chip lists every host, best first, to move that lane. A lane whose agent is not installed on its host fails with a reason. Open, Keep, and the comparison work across hosts.

Fan-outs survive a quit or crash. The next launch shows an unfinished fan-out again as a comparison, and each lane says where it stopped. Nothing runs by itself: **Start agent** or **Send prompt** finishes a lane only when clicked. **Keep** removes the other worktrees after a confirmation; **Forget** lets the fan-out go and leaves every worktree as it is. Up to four fan-outs are kept.

New containers are not offered to fan-out lanes yet, because a new container has no signed-in agent to start.

A workspace Sheprd keeps for Herdr 2 or tmux terminals offers **Fan out** too, when its folder is a Git checkout, on this computer or on an SSH, cloud or WSL host. Git creates each lane's worktree, in the folder Herdr 1 would use, and each agent starts in a Herdr 2 terminal there, labelled with its lane so a restart or a lost reply can find it again, and gets the prompt once it reports it is ready; each lane opens as a workspace behind the one you are in. Spreading sends lanes to other hosts as Smart Dispatch ranks them. Compare, **Keep** and resuming after a quit work as on Herdr 1, keeping a lane closes the other lanes' workspaces, and only terminals and checkouts the fan-out itself labelled are ended or removed.

With tmux as the terminal backend, fan-out lanes still run their agents in Herdr 2 (`herdr-core`) on their host. tmux reports nothing about a program but its name, so it cannot say when an agent's own command line is ready for its prompt, and typing into one that is not could answer a question it asks first. Only Sheprd chats publish their status in tmux.
