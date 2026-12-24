chat-rail-context = Context
chat-rail-sections = Sections
# Pull requests the agent worked on or read that are not the one of the
# branch the chat's checkout has out.
chat-rail-mentioned = Mentioned
chat-rail-worktree-panels = Worktree panels
chat-rail-automations = Automations
chat-rail-automations-attached-heading = On this tab
chat-rail-automations-scheduled-heading = Scheduled
chat-rail-automations-this-tab = this tab
chat-rail-automations-this-worktree = this worktree
chat-rail-automations-all-prs = all PRs
chat-rail-automations-scope-agent = agent
chat-rail-automations-scope-worktree = worktree
chat-rail-automations-scope-pr = PR
chat-rail-automations-scope-global = global
chat-rail-automations-running = { $count } running
chat-rail-automations-paused = paused
chat-rail-automations-starting = starting
chat-rail-automations-running-state = running
chat-rail-automations-passed = passed
chat-rail-automations-prompted = prompted
chat-rail-automations-failed = failed
chat-rail-automations-step = { $current }/{ $total }
chat-rail-agent-panels = Agent panels
chat-rail-source-agent = agent
chat-rail-source-worktree = worktree
chat-rail-source-automation = automation
chat-rail-drag-hint = Drag titles to reorder
chat-rail-reset-order = Reset order
chat-rail-empty-title = Waiting for context
chat-rail-empty-body = Pull requests, automations, worktree panels, agent panels, TODOs, shells, and changed files appear here. Drag section titles to reorder.
chat-rail-copied = Copied to clipboard
chat-rail-copied-text = Copied: { $text }
chat-rail-merge-cli = Merge with GitHub CLI
chat-rail-merge-cli-confirm = Confirm #{ $number } with local gh
chat-rail-checks-passed = { $passed } of { $total } checks passed
chat-rail-checks-more = { $count } more
chat-rail-check-timed-out = timed out
chat-rail-check-cancelled = cancelled
chat-rail-check-steps-loading = Loading steps…
chat-rail-check-steps-unavailable = Steps unavailable
chat-rail-check-log = Log
chat-rail-check-fix = Fix in chat
chat-rail-check-fix-short = Fix
chat-rail-checks = Checks
chat-rail-checks-still-running = Still running
# Where the branch's own pull request stands, in one line, and the counts
# under it.
chat-rail-verdict-merged = Merged
chat-rail-verdict-closed = Closed
chat-rail-verdict-queued = In the merge queue
chat-rail-verdict-fix = { $count ->
    [one] 1 thing to fix
   *[other] { $count } things to fix
}
chat-rail-verdict-running = Checks are running
chat-rail-verdict-ready = Ready to merge
chat-rail-verdict-review = Waiting for review
chat-rail-verdict-conversations = { $count ->
    [one] 1 open conversation
   *[other] { $count } open conversations
}
chat-rail-verdict-changes = Changes requested
chat-rail-verdict-passed = { $count ->
    [one] 1 check passed
   *[other] { $count } checks passed
}
chat-rail-verdict-approvals = { $count ->
    [one] 1 approval
   *[other] { $count } approvals
}
chat-rail-verdict-no-conflicts = No conflicts
# Its reviewers. $name is a person's name or login.
chat-rail-reviews = Reviews
chat-rail-review-unresolved = { $count } unresolved
chat-rail-review-reviewing = Reviewing
chat-rail-review-waiting = Waiting
chat-rail-review-again = Ask { $name } for another review
chat-rail-review-asked = Asked { $name } for another review
chat-rail-review-ask-failed = Could not ask for a review: { $error }
chat-rail-sent = Sent to the agent
chat-rail-send-failed = Could not send: { $error }
chat-rail-send-confirm = Send this to the agent as your message?
chat-rail-send-go = Send
chat-rail-send-cancel = Cancel
# The Pull requests section's button on the branch's own pull request once
# it is ready: it merges, or adds it to its base's merge queue.
chat-rail-merge-now = Merge now
chat-rail-merge-queue = Add to merge queue
# Why it cannot merge yet. $base is the base branch, such as main.
chat-rail-merge-why-draft = Draft
chat-rail-merge-why-conflicts = Conflicts with { $base }
chat-rail-merge-why-behind = Behind { $base }
chat-rail-merge-why-failed = { $count ->
    [one] 1 check failed
   *[other] { $count } checks failed
}
chat-rail-merge-why-blocked = Blocked by the branch's rules
chat-rail-merge-why-unknown = Waiting for GitHub to check it merges
# Merge when ready: the app merges the pull request once it can, asking the
# chat's agent to fix failed checks and conflicts on the way.
chat-rail-auto-merge = Merge when ready
chat-rail-auto-merge-on = Merges when ready ✕
chat-rail-auto-merge-stopped = Auto-merge stopped ✕
chat-rail-auto-merge-fix-checks = Sent the failed checks to the agent
chat-rail-auto-merge-fix-conflicts = Asked the agent to resolve the conflicts
chat-rail-auto-merge-fix-behind = Asked the agent to bring in the base branch
chat-rail-auto-merge-merging = Ready: merging
chat-rail-auto-merge-refused = GitHub refused the merge: { $error }
chat-rail-auto-merge-gave-up = Stopped after { $count } fixes: it still needs one
chat-rail-merge-confirm = Confirm merge #{ $number }
chat-rail-merge-running = Merging…
chat-rail-merge-not-ready = Not ready to merge: it needs passing checks and no conflicts
chat-rail-merge-started = Merging { $url }
chat-rail-merge-checking = Checking { $url } before merging
chat-rail-merge-failed = Could not merge: { $error }
# The rail section for a chat on the repository's default branch: $branch is
# its name, such as main.
chat-rail-main-ci = CI on { $branch }
chat-rail-main-ci-none = No checks
chat-rail-main-ci-failed = { $count } failed
chat-rail-main-ci-running = { $count } running
chat-rail-main-ci-passed = { $passed }/{ $total } passed
# The same section's name in the rail's Sections menu.
chat-rail-main-ci-section = CI on default branch
# The verdict alone, when the listed checks do not account for it (more
# checks than were read, or required ones not reported yet).
chat-rail-main-ci-partial = { $verdict ->
    [failed] Failed
    [running] Running
   *[passed] Passed
}

# What was sent in this chat: pictures, files, pages, and links.
chat-rail-shared = Shared here
# The agent's tabs in the rail. `+` asks the agent ($agent, such as Claude)
# for a tab; the prompt it sends is chat-rail-tabs-ask.
chat-rail-tabs-add = Ask { $agent } for a tab here
chat-rail-tabs-ask = Show me this as UI in a tab of the right pane.
chat-rail-tabs-new = New tab
chat-rail-tabs-building = { $agent } is building this tab…
chat-rail-tabs-loading = Loading this tab…
chat-rail-tabs-missing = This tab’s file could not be read.
chat-rail-tabs-mode = { $agent } shows results in tabs here
chat-rail-tabs-off = Turn off
chat-rail-tabs-close = Close { $title }
chat-rail-tabs-closed = Closed { $title }
chat-rail-tabs-undo = Undo
chat-rail-tabs-recent = Recently closed
chat-rail-tabs-reopen = Reopen { $title }
chat-rail-tabs-reopen-short = Reopen
