# The Devices overview: a tab with every device's agents and load, its
# activity over the last two hours, and the sidebar's device tree search.
# Device, host, and agent names are shown as they are.

devices-overview-title = Devices overview
devices-overview-summary = { $devices ->
        [one] { $devices } device
       *[other] { $devices } devices
    } · { $agents ->
        [one] { $agents } agent
       *[other] { $agents } agents
    }
devices-overview-add-device = Add Device
devices-overview-search = Search devices, agents, workspaces
devices-overview-tree-search = Search devices and agents
devices-overview-no-workspace = Open a workspace first
devices-overview-too-many-tabs = Too many tabs are open

# The totals across every device.
devices-overview-working = Working
devices-overview-working-of = of { $total } agents
devices-overview-blocked = Blocked
devices-overview-waiting = waiting for you
devices-overview-idle-or-done = Idle or done
devices-overview-ready = ready for work
devices-overview-online = Devices online
devices-overview-all-reachable = all reachable
devices-overview-not-connected = { $count } not connected

# The legend of agent states.
devices-overview-legend-working = Working
devices-overview-legend-blocked = Blocked
devices-overview-legend-done = Done
devices-overview-legend-idle = Idle

# The activity chart.
devices-overview-activity = Agent activity
devices-overview-last-hours = last 2 h
devices-overview-working-now = working now
devices-overview-peak = peak { $peak } in 2 h
devices-overview-hide-devices = Hide devices
devices-overview-view-devices = View all devices
devices-overview-axis-two-hours = 2 h ago
devices-overview-axis-hour = 1 h ago
devices-overview-axis-now = now
# A device's lane: agents working now of all its agents.
devices-overview-lane-now = { $working }/{ $total } now
devices-overview-lane-connecting = connecting
devices-overview-lane-offline = offline
devices-overview-lane-disabled = disabled

# The device table.
devices-overview-devices = Devices
devices-overview-column-device = Device
devices-overview-column-agents = Agents
devices-overview-column-cpu = CPU
devices-overview-column-memory = Memory
devices-overview-column-gpu = GPU
devices-overview-column-vram = VRAM
devices-overview-column-disk = Disk free
devices-overview-column-uptime = Uptime
devices-overview-offline = Offline
devices-overview-connecting = Connecting
devices-overview-disabled = Disabled
devices-overview-no-agents = No agents
devices-overview-agents-working = { $working }/{ $total } working
devices-overview-agents-blocked = { $count } blocked
devices-overview-no-match = No device, agent or workspace matches the search.
devices-overview-device-no-agents = No agents on this device.
devices-overview-device-unknown = Not connected, so its agents are unknown.
# How a device is reached, under its name: $name is a Herdr session's
# name, $target an SSH destination, $distro a WSL distribution.
devices-overview-this-machine = this machine
devices-overview-session = session { $name }
devices-overview-ssh = ssh { $target }
devices-overview-wsl = WSL · { $distro }
# A made-up host of Sheprd's demo: $host is its name.
devices-overview-demo = demo · { $host }

# Choosing how the devices show, and the host map: this computer, each way
# it reaches other devices, and those devices.
devices-overview-view-table = Table
devices-overview-view-map = Map
devices-overview-map-this = This computer
devices-overview-map-route-local = Local sessions
devices-overview-map-route-ssh = SSH
devices-overview-map-route-relay = Relays
devices-overview-map-route-wsl = WSL
devices-overview-map-route-cloud = Cloud
devices-overview-map-route-count = { $count ->
    [one] 1 device
   *[other] { $count } devices
}
devices-overview-map-too-big = Too many devices to draw as a map.

# Top-level sections inside the Devices overview tab.
devices-overview-tab-overview = Overview
devices-overview-tab-network = Network
devices-overview-tab-pairing = Pairing & Fleet

# Network topology canvas legend and toggles.
devices-overview-net-legend-direct = Direct
devices-overview-net-legend-relay = Relay tunnel
devices-overview-net-legend-fleet = Fleet link
devices-overview-net-legend-standby = Standby
devices-overview-net-toggle-fleet = Fleet links
devices-overview-net-toggle-standby = Standby relays

# Nodes, badges, and route labels in the Network tab.
devices-overview-net-local-gateway = Local gateway
devices-overview-net-local-fleet = Local gateway · Fleet #{ $id }
devices-overview-net-local-shared = Shared host · Fleet #{ $id }
devices-overview-net-badge-anchor = Anchor
devices-overview-net-badge-fleet = Fleet
devices-overview-net-badge-shared = Shared
devices-overview-net-badge-agent = Relay agent
devices-overview-net-badge-private = Private
devices-overview-net-badge-public = Public
devices-overview-net-status-online = Online
devices-overview-net-fleet-member = Fleet member
devices-overview-net-fleet-following = Fleet · following
devices-overview-net-fleet-follower = Fleet · follows this computer
devices-overview-net-fleet-tunneled = Fleet · synced via tunnel
devices-overview-net-fleet-synced-via = Fleet · synced via { $relay }
devices-overview-net-relay-agent = sheprd-relay-agent
devices-overview-net-grants = { $count ->
    [one] 1 computer granted
   *[other] { $count } computers granted
}
devices-overview-net-route-local = Local
devices-overview-net-route-direct = Direct SSH
devices-overview-net-route-wsl = WSL
devices-overview-net-route-cloud = Cloud
devices-overview-net-route-relay = Relay
devices-overview-net-route-via = via { $relay }
devices-overview-net-relay-listening = Listening
devices-overview-net-relay-listening-ms = Listening · { $ms } ms
devices-overview-net-relay-standby = Standby
devices-overview-net-relay-failed = Failed
devices-overview-net-relay-off = Inactive
devices-overview-net-relay-detail = { $endpoint } · { $count ->
    [one] 1 host
   *[other] { $count } hosts
}
devices-overview-net-insp-relay = { $endpoint } · { $status } · { $count ->
    [one] 1 host
   *[other] { $count } hosts
}
devices-overview-net-join = { $first } · { $second }
devices-overview-net-ms = { $ms } ms
devices-overview-net-phone-connected = Connected
devices-overview-net-phone-paired = Paired
devices-overview-net-phone-via = Paired via { $computer }
devices-overview-net-phone-direct = Paired with this computer

# Network inspector and grouped lists.
devices-overview-net-insp-this = { $relays ->
    [one] 1 listening relay
   *[other] { $relays } listening relays
} · { $working }/{ $total } working
devices-overview-net-action-pair = Pair device
devices-overview-net-action-fleet-settings = Fleet settings
devices-overview-net-action-relay-settings = Manage relays
devices-overview-net-action-remote-settings = Remote settings
devices-overview-net-action-open-host = Open host
devices-overview-net-hosts-heading = Fleet & connected hosts
devices-overview-net-relays-heading = Sheprd relays
devices-overview-net-phones-heading = Paired phones
devices-overview-net-click-to-trace = Click a node or host to trace its path
devices-overview-net-no-hosts = No remote hosts connected yet.
devices-overview-net-no-relays = No Sheprd relays configured yet.

# Pairing & Fleet tab.
devices-overview-net-join-waiting = { $name } wants to join your fleet
devices-overview-net-join-review-hint = Review and confirm admission in Settings > Fleet.
devices-overview-net-join-review = Review in Fleet
devices-overview-net-fleet-active = Fleet #{ $id }
devices-overview-net-fleet-shared-host = Shared with Fleet #{ $id }
devices-overview-net-fleet-none = Not in a fleet yet
devices-overview-net-fleet-none-desc = Create or join a fleet in Settings > Fleet to share hosts and sync across devices.
devices-overview-net-fleet-summary = { $members ->
    [one] 1 member
   *[other] { $members } members
} · { $online } online · { $relays ->
    [one] 1 relay listening
   *[other] { $relays } relays listening
}
devices-overview-net-pair-phone-title = Pair a phone
devices-overview-net-pair-phone-desc = Show a QR code to pair iOS or Android with this computer.
devices-overview-net-configure-relays-title = Configure Sheprd relays
devices-overview-net-configure-relays-desc = Add public or private relays for end-to-end encrypted tunnels.
