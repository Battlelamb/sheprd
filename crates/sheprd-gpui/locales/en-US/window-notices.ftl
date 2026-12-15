# The main window's brief notices: flashes over the terminal, the status
# line's errors, the config diagnostic cards, and the agent skill offer.

# A request to the daemon that could not be sent. $operation names it, as
# window-notices-navigate does or as the daemon's method name, and $error
# says why.
window-notices-request-failed = { $operation }: { $error }
# Moving focus to a workspace, tab, or pane.
window-notices-navigate = Navigate
window-notices-recent-panes-needs-surface = Recent Pane needs a newer Herdr daemon.
window-notices-annotate-pages-unsupported = Annotating pages needs macOS, Windows, or Linux on X11
window-notices-scrollback-needs-newer = Opening scrollback needs a newer Herdr daemon
window-notices-clear-needs-newer = Clear Pane needs a newer Herdr daemon.
window-notices-move-tabs-needs-newer = Moving tabs needs a newer Herdr daemon.
# A scroll-to-bottom request for the pane an agents-list row names, whose
# click found the pane already shown; $error says why it could not be sent.
window-notices-scroll-bottom-failed = Scroll to bottom not sent: { $error }

# The agent skill: installed where one agent looks ($path), or where
# several do ($count places).
window-notices-skill-installed-at = Installed the browser skill at { $path }
window-notices-skill-installed-places =
    { $count ->
        [one] Installed the browser skill in { $count } place
       *[other] Installed the browser skill in { $count } places
    }
# The one-time offer to install the agent skills.
window-notices-skill-offer-title = Let agents show you pages?
window-notices-skill-offer-body = Agents in your panes can open pages and HTML drafts in browser tabs here, read the notes you pin on them, write automations for you to approve, and write mods that extend this app. Skills teach them how.
window-notices-skill-offer-detail = Install writes herdr-gpui-browser/SKILL.md, herdr-automations/SKILL.md, herdr-mods/SKILL.md, and sheprd-review-services/SKILL.md (with its references and example server) into ~/.claude/skills and ~/.agents/skills, whichever exist, and keeps them up to date. A skill of any of those names you wrote yourself is left alone. Remove them any time in Settings.
window-notices-skill-offer-install = Install
window-notices-skill-offer-decline = Not now
# The one-time offer to move Herdr.app to Sheprd.app, as a new install names
# it. $from and $to are the two paths.
window-notices-rename-offer-title = Rename Herdr to Sheprd?
window-notices-rename-offer-body = This app is installed as { $from }. New installs are named { $to }. Rename it and restart?
window-notices-rename-offer-detail = Your terminals keep running, and settings and sign-ins stay as they are. The old name is kept as a hidden link, so scripts that use it keep working. You will not be asked again.
window-notices-rename-offer-confirm = Rename and Restart
window-notices-rename-offer-decline = Not now
# The same offer for an app Homebrew installed, which cannot rename itself:
# it shows the commands that reinstall it, and copies them. $from is its path.
window-notices-rename-homebrew-title = Herdr is now Sheprd
window-notices-rename-homebrew-body = This app was installed with Homebrew as { $from }, which keeps the old name on every upgrade. To get Sheprd.app, run these commands in a terminal, even one here:
window-notices-rename-homebrew-detail = You lose nothing: uninstalling removes only the app. Your settings, sign-ins, saved tabs, and history are kept, and your terminals keep running. Then quit Sheprd and open it again from Applications. You will not be asked again.
window-notices-rename-homebrew-copy = Copy Commands
window-notices-rename-commands-copied = Copied the reinstall commands
# Moving the app failed; $error says why.
window-notices-rename-failed = Could not rename the app: { $error }

# Entering zen mode says how to leave it: by the command's name when it
# has no shortcut, else by its $key.
window-notices-zen-command = Zen mode: run Toggle Zen Mode to leave
window-notices-zen-key = Zen mode: { $key } to leave
# Shown once when a drag went to a program that takes the mouse.
window-notices-shift-select = Hold Shift and drag to select text

# The config diagnostic cards: the label of the app's own cards (the
# daemon's card is labeled with the device's name), the copied command
# chip, and the fold button's name for screen readers.
window-notices-diagnostic-app = Sheprd
window-notices-diagnostic-copied = Copied the command
window-notices-diagnostic-full = Full message

# A checkpoint restore finished in the background: $branch is the
# checkout's branch, $error why it failed.
window-notices-checkpoint-restored = Restored a checkpoint of { $branch }
window-notices-checkpoint-not-restored = Checkpoint not restored: { $error }
# $cause is what the failed Git commands or worker reported.
window-notices-checkpoint-not-restored-cause = Checkpoint not restored: { $error }: { $cause }

# Background auto-pull fast-forwarded one or more local branches from their remote.
window-notices-auto-pulled-branch = Pulled { $branch } from remote
window-notices-auto-pulled-branches =
    { $count ->
        [one] Pulled { $count } branch from remote
       *[other] Pulled { $count } branches from remote
    }

# Background or manual CLI auto-updater upgraded one or more coding agent CLIs.
window-notices-cli-updated = Updated { $agent } CLI
window-notices-cli-updated-version = Updated { $agent } CLI ({ $version })
window-notices-clis-updated =
    { $count ->
        [one] Updated { $count } agent CLI
       *[other] Updated { $count } agent CLIs
    }
