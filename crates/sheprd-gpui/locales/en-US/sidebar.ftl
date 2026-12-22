# The sidebar beside the terminals: its headings, rows, footer, and the
# compact rail. Names of workspaces, branches, agents, and devices are the
# user's and the daemon's, never messages.

# Headings over the lists. Lowercase in English; a layout with title case
# capitalizes the first letter.
sidebar-header-spaces = spaces
sidebar-header-devices = devices
sidebar-header-agents = agents
# What a screen reader calls each list.
sidebar-label = Sidebar
sidebar-workspaces-label = Workspaces
sidebar-devices-label = Devices
sidebar-agents-label = Agents
# After a paused device's name: it is listed, but not connected.
sidebar-host-paused = paused
# The heading's button that folds every host, or unfolds them all when
# they all are; its tooltip and its name for screen readers.
sidebar-collapse-all-hosts = Collapse all hosts
sidebar-expand-all-hosts = Expand all hosts
# The heading's button that pauses every saved remote host (leaving Local
# connected), or resumes them all when every one of them is already paused.
sidebar-pause-all-but-local = Pause all but local
sidebar-resume-all-remote = Resume all remote hosts
# Shown in place of the agents list when it is empty.
sidebar-no-agents = no agents
sidebar-no-matching-agents = no matching agents

# The footer's buttons, lowercase like the headings, and their names for
# screen readers and tooltips.
sidebar-new = new
sidebar-new-workspace = New workspace
sidebar-menu = menu
sidebar-menu-label = Menu

# The agents header's sort, which a click toggles: by workspace, or the
# agents that want attention first.
sidebar-sort-grouped = grouped
sidebar-sort-priority = priority
# A screen reader's name for the sort button; $sort is one of the above.
sidebar-agents-sort = Sort agents: { $sort }
# A plugin's agents view, which names itself; $view is the plugin's name.
sidebar-agents-view = Agents: { $view }

# An agent's or workspace's status, as its row's state text shows it.
# Lowercase in English, matching what the terminal client prints.
sidebar-status-working = working
sidebar-status-blocked = blocked
sidebar-status-done = done
sidebar-status-idle = idle
sidebar-status-closed = closed
sidebar-status-unknown = unknown

# The word at the end of a chat's row, kept short.
# How long ago a chat answered.
sidebar-word-age-days = { $count }d
sidebar-word-age-hours = { $count }h
sidebar-word-failed = Failed
sidebar-word-hours = { $hours }h { $minutes }m
sidebar-word-minutes = { $count }m
sidebar-word-now = now
sidebar-word-permission = Permission
sidebar-word-question = Question
sidebar-word-running = { $count } running
sidebar-word-sign-in = Sign in
sidebar-word-starting = Starting
# A turn that began less than a minute ago.
sidebar-word-under-minute = <1m

# A row's name for screen readers is its parts joined by this separator.
sidebar-spoken-separator = {", "}
sidebar-spoken-linked-worktree = linked worktree
sidebar-spoken-closed-folder = closed folder
# What a screen reader adds for a workspace on a checkout another one
# shares, and while agents work in both at once.
sidebar-spoken-shared-checkout = shares a checkout
sidebar-spoken-shared-checkout-contended = shares a checkout with a working agent
sidebar-spoken-connected = connected
sidebar-spoken-disconnected = disconnected
# How many of a device's agents work; $count reads like "2/5".
sidebar-spoken-working = { $count } working

# The compact rail's tooltips. Each wraps the one before it: an agent or
# workspace $name, then where it is, its status, and the device it runs on.
sidebar-rail-in = { $name } in { $place }
sidebar-rail-status = { $text } ({ $status })
sidebar-rail-host = { $host }: { $text }
# A device's letter whose rows are folded away; $host is its name.
sidebar-rail-collapsed = { $host } (collapsed)

# The tooltip on the mark before a device's name: where it runs and how it
# is reached. $provider is a cloud provider's name. $noun is a key naming
# what the provider calls its machines; translate each variant, not the keys.
sidebar-origin-local = This machine
sidebar-origin-ssh = SSH host
sidebar-origin-lan = Local network host over SSH
# $route is the route an SSH host's connection uses now, with its last ping
# when known, such as "Local · 3 ms" or "Relay (fra1) · 45 ms".
sidebar-origin-route = Route: { $route }
sidebar-origin-tailscale = Tailscale host over SSH
sidebar-origin-relay = Relay host over SSH
sidebar-origin-wsl = WSL distribution
sidebar-origin-cloud = { $provider } { $noun ->
        [VM] VM
        [container] container
        [sandbox] sandbox
        [sprite] sprite
        [workspace] workspace
       *[machine] machine
    }
sidebar-origin-cloud-ssh = { $provider } { $noun ->
        [VM] VM
        [container] container
        [sandbox] sandbox
        [sprite] sprite
        [workspace] workspace
       *[machine] machine
    } over SSH

# $error is why the daemon refused to reorder the workspaces.
sidebar-workspace-move-not-sent = Workspace move not sent: { $error }

# The badge on a repository's own checkout, the first card of its group in
# the Orca layout.
sidebar-primary = primary
sidebar-spoken-muted = notifications muted
# A row's badge, in place of a pull request number: its branch has commits and
# no pull request yet. Keep it about as short as "#123".
sidebar-pull-request-unopened = +PR
# A stacked pull request's number and its layer: $position of $size, from the bottom.
sidebar-pull-request-stacked = { $number } { $position }/{ $size }

# The agents header's coordinator group filter, which a click steps through;
# a group's own name stands in for this label once one is picked.
sidebar-group-all = all groups
# A screen reader's name for that button; $group is the label it shows.
sidebar-agents-group = Agent group: { $group }
# A screen reader's name for a coordinator's row; $row is its usual name.
sidebar-coordinator-row = Coordinator: { $row }
# The clickable line beneath a space row showing the issue, pull request, or
# task it was created from; $identifier is its number or ID (such as "#377")
# and $title is its title.
sidebar-origin-created-from = Created from { $identifier }: { $title }
sidebar-origin-created-from-id = Created from { $identifier }

# Hovering the link mark. $workspace is the other space's name.
sidebar-shared-checkout-hint = This space shares files and a branch with { $workspace }. Right-click to create a separate worktree.
# The same, while agents work in this workspace and in the other one at once,
# so their changes can overwrite each other's.
sidebar-shared-checkout-contended-hint = Agents work here and in { $workspace } at once, in the same folder: their changes can overwrite each other's. Right-click it for a worktree of its own.
sidebar-agent-watching = { $count ->
    [one] One guest is watching this shared session
   *[other] { $count } guests are watching this shared session
}

# Hovering the lock mark on a workspace row that comes from the Herdr desktop
# app's read-only document.
sidebar-herdr-app-read-only-hint = Owned by the Herdr app (read-only). Open new tabs and splits there.
# The Spaces header toggle cycling between by-host, merged with host sub-groups, and merged with hosts hidden.
sidebar-merge-hosts-merged = Merged
sidebar-merge-hosts-hide-host = Hide host
sidebar-merge-hosts-by-host = By host
sidebar-merge-hosts-merged-hint = Showing unique projects grouped by host (click to hide host headings)
sidebar-merge-hosts-hide-host-hint = Showing all worktrees directly under each project without host headings (click to group by host)
sidebar-merge-hosts-by-host-hint = Grouping by host (click to merge all hosts by project)

# The pulse in a workspace row's status slot while a chat in it runs a
# monitor, as the chat's right rail lists them under Monitors.
sidebar-monitors-running = { $count ->
    [one] A monitor is running
   *[other] { $count } monitors are running
}

# The row ending a repository's group that folds its worktrees left alone
# for a week; clicking it lists them again.
sidebar-older-worktrees = { $count ->
    [one] 1 older worktree
   *[other] { $count } older worktrees
}

# The Workspaces/Groups header popover and its controls in Moonframe layouts.
sidebar-view-section = SIDEBAR VIEW
sidebar-view-workspaces-desc = All hosts, repositories & worktrees
sidebar-view-project-groups = Project Groups
sidebar-view-project-groups-desc = Custom folders & multi-repo agents
sidebar-view-switch-tooltip = Switch sidebar view or host grouping
sidebar-host-grouping-section = HOST GROUPING
sidebar-host-grouping-by-host-desc = Grouped under each device
sidebar-host-grouping-merged = Merged by project
sidebar-host-grouping-merged-desc = Same repo combined across hosts
sidebar-host-grouping-hide-host = Hide host headings
sidebar-host-grouping-hide-host-desc = Flat worktrees directly under repos
sidebar-project-group-new = New project group
sidebar-project-group-placeholder = Group name
sidebar-project-group-remove = Remove group
sidebar-project-group-cancel = Cancel
sidebar-project-group-ungrouped = Ungrouped
sidebar-project-group-empty = No project groups yet. Click + to group repos together.
sidebar-groups-by-repository = By repository
sidebar-group-folded = { $group }, folded
