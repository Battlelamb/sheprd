# The Usage section's You page: the person's own use of Sheprd, folded from
# their agents' session history (prompts, estimated hours, streaks) and from
# what the app counted itself (clicks, keys, pointer travel, commands).

usage-you-range-year = 365d
usage-you-updating = Updating…
usage-you-loading = Reading your history…
usage-you-error = Could not read your history: { $error }
usage-you-empty = No prompts in this span yet. Sheprd counts the prompts you send Claude Code, Codex, Pi and omp, from their session files on this computer and the machines it connects to.
# Agent hours per hour of yours: $value is like 2.4.
usage-you-leverage = Leverage
usage-you-leverage-value = { $value }×
usage-you-leverage-note = Agent hours per hour of yours
usage-you-leverage-none = Not enough yet
usage-you-active = Your hours
usage-you-active-note = Estimated from when you prompted
usage-you-agents = Agent hours
usage-you-agents-note = Summed across agents working at once
usage-you-prompts = Prompts sent
usage-you-prompts-note = { $sessions ->
        [one] In one session
       *[other] In { $sessions } sessions
    }
usage-you-worktrees = New worktrees
usage-you-worktrees-note = First used in this span
usage-you-streak = Streak
usage-you-streak-value = { $days ->
        [one] One day
       *[other] { $days } days
    }
usage-you-streak-note = Longest { $longest } · { $active } active days
# The change from the span before. $direction is up or down; $percent is a whole number; $range is 7d, 30d, 90d or 365d.
usage-you-change = { $direction ->
        [up] ▲
       *[down] ▼
    } { $percent }% vs previous { $range }
# Durations: $hours and $minutes are whole numbers.
usage-you-hours = { $hours } h
usage-you-minutes = { $minutes } min
usage-you-chart = Hours per day
usage-you-chart-you = You
usage-you-chart-agents = Agents
# The hovered day: $day is a date, $you and $agents durations, $prompts a count.
usage-you-chart-day = { $day } · you { $you } · agents { $agents } · { $prompts ->
        [one] one prompt
       *[other] { $prompts } prompts
    }
usage-you-hours-of-day = When you prompt
usage-you-night = { $percent }% between 10 pm and 5 am
usage-you-every-day = Every day
usage-you-prompting = Your prompts
usage-you-median-words = Words per prompt
usage-you-words = Words written
usage-you-phone = From the phone
usage-you-images = With an image
usage-you-hands = In the app
usage-you-clicks = Clicks
usage-you-keys = Keystrokes
usage-you-pointer = Pointer travel
usage-you-shortcuts = By shortcut
# Pointer travel: $meters is a whole number, $km has one decimal.
usage-you-meters = { $meters } m
usage-you-km = { $km } km
usage-you-hands-since = Counted inside Sheprd since { $day }, never which keys
usage-you-hands-none = Sheprd starts counting clicks and keys now; only counts, never which keys.
usage-you-devices = Where you prompted from
usage-you-device-desktop = Sheprd desktop
usage-you-device-phone = Sheprd on a phone
usage-you-device-terminal = Sheprd terminal
usage-you-device-other = Straight in the agent
usage-you-agents-share = Agents
usage-you-models = Models
usage-you-projects = Projects by agent hours
usage-you-commands = Commands you run most
usage-you-commands-none = None counted yet
usage-you-count = { $count }
usage-you-note = Hours are estimates: each prompt counts the time since your previous one, at most 10 minutes; agents count the pauses between their steps, at most 10 minutes each. History goes back to { $day }.
usage-you-note-empty = Hours are estimates: each prompt counts the time since your previous one, at most 10 minutes; agents count the pauses between their steps, at most 10 minutes each.
# Share on X: the card is copied and saved, then X opens with the text filled in.
usage-you-share = Share on X
usage-you-sharing = Preparing card…
# Shown on the button until the You summary it shares is read.
usage-you-share-loading = Share on X…
usage-you-design-title = Choose a card to share
usage-you-design-classic = Classic
usage-you-design-classic-note = Leverage, tiles, a bar per day
usage-you-design-receipt = Receipt
usage-you-design-receipt-note = A till receipt of your span
usage-you-design-story = Story
usage-you-design-story-note = Portrait, for phone stories
usage-you-design-grid = Grid
usage-you-design-grid-note = A square per day
# The person's estimated hours a day, averaged over the days since their history began.
usage-you-daily = A day with Sheprd
# $days is how many days the average covers.
usage-you-daily-note = Average over { $days } days since you started
usage-you-share-done-title = Card copied
# $path is where the card was saved.
usage-you-share-done = Paste it into your post on X. It's also saved as { $path }.
usage-you-share-failed-title = Could not make the card
# $error says why the card could not be drawn, as the renderer put it.
usage-you-share-draw-failed = The card could not be drawn: { $error }
# $path is where the card was to be saved; $error is the system's reason.
usage-you-share-save-failed = Could not save { $path }: { $error }
usage-you-share-no-folder = There is no folder to save the card in.
