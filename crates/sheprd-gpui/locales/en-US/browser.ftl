# Browser tabs: web pages and files an agent wrote, shown beside a
# workspace's terminals.

browser-unsupported = Browser tabs need macOS, Windows, or Linux on X11
browser-xwayland-hint = For browser tabs, enable “Browser tabs on Wayland” in Settings → General and restart Sheprd.
browser-no-pages = Embedded pages need macOS, Windows, or Linux on X11
browser-open-workspace-first = Open a workspace first
browser-too-many-tabs = Too many browser tabs are open

# The address field above a page.
browser-address-placeholder = Enter an address
browser-address-invalid = Not an http or https address

# The button that starts or stops taking notes on the page for an agent.
browser-annotate = Annotate

# What a tab shows where its page is not there yet. $error is why the
# system could not create the page, in its own words.
browser-page-failed = Could not show this page: { $error }
browser-page-empty = Type an address above and press Return.
browser-page-unsupported = This session cannot show pages in the window; open it in the system browser.
browser-page-loading = Loading…

# Tab titles. A new tab has no address yet.
browser-tab-new = New Tab
# A review of a checkout's changes. $branch is its branch.
browser-tab-review = Review · { $branch }
# An orchestrator tab. $repo is a repository's name.
browser-tab-orchestrator = Orchestrator · { $repo }
browser-tab-devices = Devices
browser-tab-demo-journal = Demo Journal
browser-tab-terminal = Terminal
browser-tab-machine = { $name }

# Confirmation card when a local page opened in the system browser calls
# `sheprd.send(...)`. The page cannot confirm or send on its own.
# $summary is the one-line summary the page sent.
browser-loopback-result-title = The page sent a result: { $summary }
browser-loopback-result-title-empty = The page sent a result
browser-loopback-result-question = Send to agent?
browser-loopback-result-no-agent = No agent pane is linked; copy the result instead.
browser-loopback-result-send = Send to agent
browser-loopback-result-copy = Copy
browser-loopback-result-dismiss = Dismiss
browser-loopback-result-sent = Sent result to agent
browser-loopback-result-kept = Kept result for agent
browser-loopback-result-copied = Result copied
# Shown when more than one page result is waiting for confirmation.
browser-loopback-result-queued = 1 of { $count }

browser-phone-request = { $device } wants to see this signed-in tab
browser-phone-watching = { $device } is watching this tab
browser-phone-claim = Allow { $device } to control this tab?
browser-phone-control = { $device } is controlling this tab
browser-phone-allow = Allow once
browser-phone-stop = Stop
browser-phone-in-use = Stop phone control to use this page here.
browser-phone-pending-label = Phone request · { $title }
browser-phone-watch-label = Sharing · { $title }
browser-phone-label = Phone control · { $title }

browser-simulator-view-request = { $phone } wants to watch { $target } including everything on its screen.
browser-simulator-claim-request = Allow { $phone } to control { $target } and pause agent input?
browser-simulator-watching = { $phone } is watching { $target }
browser-simulator-control = { $phone } controls { $target } · Agent input paused
