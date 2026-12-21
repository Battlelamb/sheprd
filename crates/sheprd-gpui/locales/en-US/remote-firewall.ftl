# The window that asks before the firewall change runs: the system's
# password dialog follows, so the person knows what it is for.
remote-firewall-title = Firewall for remote control
remote-firewall-heading = Allow the firewall change?
remote-firewall-open = Sheprd will open port { $port } in the firewall so phones can reach remote control. A system dialog will then ask for administrator approval.
remote-firewall-move = Sheprd will move the firewall rule from port { $from } to port { $to } so phones can reach remote control. A system dialog will then ask for administrator approval.
remote-firewall-rezone = Sheprd will move the firewall rule for port { $port } to the zones of the interfaces remote control now listens on, so phones can reach remote control. A system dialog will then ask for administrator approval.
remote-firewall-close = Sheprd will close the firewall rule for port { $port }, as remote control is turning off. A system dialog will then ask for administrator approval.
remote-firewall-allow = Allow
remote-firewall-decline = Not now
