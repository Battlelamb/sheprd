# The status bar along the window's foot.

status-bar-label = Status bar
# The connection to the Herdr daemon, shown while it is not simply
# connected. "Herdr server" is the daemon.
status-bar-connecting = Connecting...
status-bar-starting-daemon = Starting Herdr server...
status-bar-awaiting-snapshot = Connected; waiting for snapshot
status-bar-connected = Connected
status-bar-disconnected = Disconnected
status-bar-detached = Detached (daemon still running)
# $status is one of the above, $error what went wrong.
status-bar-status-error = { $status }: { $error }
# A tab-related operation that temporarily holds the daemon's single tab-start slot.
status-bar-checking-worktree-setup = Checking worktree setup...
status-bar-preparing-worktree-script = Preparing worktree script...
status-bar-worktree-script-approval = Waiting for worktree script approval...
status-bar-opening-worktree-script = Opening worktree script tab...
status-bar-opening-chat-tab = Opening chat tab...
status-bar-reopening-agent-tab = Reopening agent tab...
status-bar-preparing-cloud-setup = Preparing cloud setup...
# A host that authenticates over Tailscale SSH holds the connection until the
# user proves their identity in a browser. The bar has no room for the address,
# so this names what waits and the item itself opens it, with the full address
# as its tooltip. Nothing opens before the person being checked clicks.
status-bar-tailscale = Tailscale SSH: verify your identity
# Pane resize mode, which has no control on screen; keep the key names.
status-bar-resize = Resize
status-bar-resize-keys = h j k l or arrows resize, Esc ends
status-bar-theme = Theme
status-bar-shortcuts = Shortcuts
status-bar-report-issue = Report issue
# The button holding the items a full bar had no room for, and its name for
# a screen reader. The shelf it opens groups them under the four titles.
status-bar-overflow = +{ $count }
status-bar-overflow-label = { $count ->
    [one] One more status bar item
   *[other] { $count } more status bar items
}
status-bar-lens-agents = Agents
status-bar-lens-system = System
status-bar-lens-network = Network
status-bar-lens-tools = Tools
status-bar-update-available = Update available
# A screen reader's name for the version button; $version is the app's.
status-bar-version = Version { $version }
# The focused agent's model; $model is the agent's own name for it.
status-bar-model = Model { $model }
status-bar-change-model = Change model
# The keep-awake cup: its name, and its tooltip while on and off. A
# right-click holds it until every agent finishes its work.
status-bar-awake-display = Keep the display awake
status-bar-awake-system = Keep the system awake
status-bar-awake-until-agents = until agents finish
status-bar-awake-display-until-agents = Keeping the display awake until agents finish
status-bar-awake-system-until-agents = Keeping the system awake until agents finish
status-bar-awake-display-on = Keeping the display awake · Right-click: until agents finish
status-bar-awake-system-on = Keeping the system awake · Right-click: until agents finish
status-bar-awake-display-off = Keep the display awake · Right-click: until agents finish
status-bar-awake-system-off = Keep the system awake · Right-click: until agents finish

# The Devices item: how many of the other devices are connected, and the
# list of those that are not.
status-bar-hosts-summary = { $online } of { $total } devices connected
status-bar-hosts-all-connected = Every device is connected.
status-bar-hosts-overview = Devices overview
status-bar-hosts-network = Network map
# A paused device in the list: clicking resumes it.
status-bar-hosts-resume = Paused · click to resume
