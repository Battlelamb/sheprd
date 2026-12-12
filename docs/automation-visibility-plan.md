# Plan: see what automations do, and answer them

Automations already start agents, wait on CI and Greptile, and run steps on
every host, but Sheprd shows little of it outside the Automations section. An
agent an automation started looks exactly like one the person started, a
script that paused itself is easy to miss, and a run has no way to stop and
ask before something risky such as a push. This plan adds three things:

1. **An origin tag** on every agent an automation started.
2. **Needs you, with the cause**: automation states that wait on the person,
   in the Overview, each with its own action.
3. **A `confirm` step**: a run stops, the person allows or denies from the
   desktop or the phone, and a denial or timeout ends the run.

Read `AGENTS.md` and `docs/automations.md` first.

Mockups: `docs/mockups/automation-visibility/` (`sidebar`, `overview`,
`confirm`, and `phone`, each an HTML page and its PNG). They are HTML
sketches in Sheprd's colours, not native captures; existing UI is dimmed
and what this plan adds is outlined.

## Why not a coordinator agent

A Moshi-style "Chief" (one agent session that answers other agents'
approvals by rules) was mocked and dropped. Most of what it does is already
an automation (`on_pr`, `pr_check { wait }`, `pr_agents`, schedules), with an
approved plan, caps, and a run log. A second engine in an agent session
would repeat the sidebar and Overview, cost tokens while idle, and put a
model between the person and every approval. Instead, the approved script
is the policy, the run log is the record of decisions, and the questions a
script asks go straight to the person.

## Where things stand

- `sheprd-automate` labels the terminals its agents run in
  `sheprd.automation={script}-{run}` on Herdr 2 and tmux
  (`crates/sheprd-automate/src/herdr_core.rs:30`, `tmux.rs:107`). Sheprd
  never reads it: `own_label` hides every `sheprd.*` label
  (`crates/sheprd-gpui/src/sidebar/agents/listed.rs:241`).
- On Herdr 1, terminal agents are started as `herdr agent start
  "{script}-{run}"` (`agents.rs:734`), chat agents carry no marker, and
  `ClientShellAgent` has no labels. Each run's `StepRecord` does record the
  pane or terminal its agent used (`crates/sheprd-automation/src/report.rs:449`).
- The GUI reads each host's `herdr-automate status --json`
  (`crates/sheprd-gpui/src/automations/fetch.rs:180`). `ScriptState` is
  `AwaitingApproval | Active | Paused | Disabled | Invalid`; "new" and
  "changed since approved" are both `AwaitingApproval`, told apart only by
  the `reason` text (`crates/sheprd-automate/src/report.rs:62`).
- `model::needs_you` counts a script awaiting approval or whose last run
  failed (`crates/sheprd-gpui/src/automations/model.rs:97`). It feeds the
  activity bar count only. The Overview lists no automation state; its only
  run rows are failed orchestrator runs (`overview.rs:282`).
- A step can already block: `pr_check { wait }` polls on the run's thread,
  sleeping in slices that end early on a stop or deadline
  (`crates/sheprd-automate/src/pr_gate.rs:87`). Reports have no waiting
  state: `StepState` is `Running | Succeeded | Failed | Halted`.
- Phones see no automations. Phone actions reach Sheprd as asks queued in
  the remote-control daemon, which Sheprd collects and answers
  (`crates/sheprd-remote-control/src/control.rs:1`, `control/changes.rs`).

## 1. Origin tag

**Shared parsing.** Add a `RunLabel { script, run }` type to
`sheprd-automation` with `format` and `parse` (split at the last `-`, run is
digits), used by `sheprd-automate` when it labels and by Sheprd when it
reads. Move `RUN_LABEL` there too; `herdr_core.rs` re-exports it.

**Matching agents.**

- Herdr 2 and tmux: read the label from `TerminalInfo.labels`, which sidebar
  rows (`CoreAgent`) and `core_overview_rows` already hold.
- Herdr 1: the status Sheprd polls has only `RunSummary` values, and the
  panes an agent step used are in `StepRecord.pane`, which only `runs show
  ID` returns. `RunSummary` therefore gains an optional `agent_panes` list:
  the pane or terminal each agent step of the run opened
  (`#[serde(default)]`, so a status from an older daemon reads as empty).
  It sits beside the existing `agents` count, which stays as it is. Sheprd
  matches a row's pane against it. Report structs accept unknown fields, so
  older desktops ignore the new list. Status keeps only the last 50 runs, so an agent from
  an older run loses its tag; that is acceptable for a hint. Do not match
  on agent names, which people can reuse.

**What shows.**

- A small chip with `icons/automations.svg` and the script name on sidebar
  rows, Overview rows, and Go To results. Its tooltip names the run and
  trigger; clicking it opens the run's page.
- An Overview filter, **From automations**.
- The phone, in phase 4: the agent snapshot sent to phones gains an
  optional `automation` field.

## 2. Needs you, with the cause

The Overview's waiting card gains automation items, read from the status
Sheprd already polls for the activity bar. Each names its script and offers
one action:

| Cause | Shown as | Action |
| --- | --- | --- |
| A `confirm` step waits (part 3) | The question, run, time left | **Allow**, **Deny**, Open run |
| An automation's agent waits for input | The existing agent row, with the tag | Existing Reply |
| Script paused after failed runs | Last run's `detail`, failing step | **See log**, **Resume** |
| Script changed since approved | Lines changed, "won't run until approved" | **Review & approve** (the existing dialog) |
| New script awaiting first approval | Name, repository | **Review & approve** |

To tell a change from a new script without reading English, `ScriptStatus`
gains `approved_before: bool` (`#[serde(default)]`, so an older daemon
reads as `false`). `needs_you` adds `Paused` when the reason is the failure
pause and adds waiting confirms. Snooze and Settle work on these items as on
agents. A notification goes out once per cause, through the existing
notification settings and quiet hours.

## 3. The `confirm` step

```lua
sheprd.on_pr({ on = "greptile_below_5" }, function(fire)
  agent { harness = "claude", space = fire.pr, prompt = "Fix the findings" }
  pr_check("greptile_5", { wait = "30m" })
  confirm { "Push {pr_branch}?", detail = "Greptile {greptile_score}", timeout = "10m" }
  sh "git push"
end)
```

**Semantics.**

- `confirm { question, detail?, timeout?, check? }`. `timeout` defaults to
  10 minutes, at most 24 hours. Tokens in `question` and `detail` are
  filled like other steps.
- Allow succeeds. Deny and timeout fail. With the default `check = true` a
  failure stops the run, recorded as denied or expired, and nothing after it
  runs. With `check = false` the script branches on `.ok`, as `pr_check`
  does. The planner already explores both outcomes.
- A denied or expired confirm is never asked again within the run. The next
  firing asks afresh.
- Only one confirm per run waits at a time; a run is sequential.
- It counts against the run's wall time. While it waits, the run holds no
  agent slot.

**Daemon.** Add `Confirm` to the `kinds!` list and the `Step` enum
(`crates/sheprd-automation/src/step.rs`), its reader and plan text, token
fill (`tokens.rs`), and an executor beside `pr_gate.rs` that writes a
pending confirm to the store and naps like `pr_gate::nap` until it is
answered, stopped, or expired. The waiting step stays `StepState::Running`
in reports: desktops reject unknown `StepState` and `RunState` values, so a
new value would make `runs show` unreadable to older ones. What waits goes
in an optional `RunSummary.waiting { step, question, detail, asked_at,
expires_at, id }` instead, which older desktops ignore and newer ones use
to draw the step as waiting.

**Answering.** `herdr-automate confirm ID --allow|--deny` records the answer
and the run wakes within a second. `id` is a random value per question, so a
stale or replayed answer cannot hit a later confirm. The rules follow
`approve`:

- Refused when `HERDR_PANE_ID` or `HC_TERMINAL_ID` is set, so an agent in a
  pane cannot answer its own run's question.
- Sheprd runs it outside any pane, as it does `approve --hash`.
- As with approval, this guards against mistakes, not a hostile agent with
  a shell; the doc says so.

`herdr-automate confirms [--json]` lists what waits, and can run anywhere.
Answering stays out of the `sheprd` CLI on purpose: the CLI contract asks
for a command per action, and this is the exception, documented as such in
`docs/cli.md`.

**Desktop.** The Overview item, a notification with Allow and Deny, and the
run's step in the chat rail's Automations section all show the same
question. Allow and Deny go from Sheprd's own UI to the host, never through
an agent or a Luau view.

## 4. Phone

- Sheprd publishes pending confirms to the remote-control daemon with the
  host and `id`. Phones show the same card in their Overview and get a push
  whose Allow action requires an unlocked device.
- An answer from the phone waits in the daemon as a new ask. Sheprd collects
  it with `ConfirmAsks`, runs `herdr-automate confirm` on that host, and
  replies `ConfirmAnswer` with the outcome, following `ChangeAsks`.
- The first answer wins. Others get "already answered" or "expired", and
  every device drops the card.
- The agent snapshot gains the optional `automation` tag from part 1.
- Build iOS and Android together, from existing design system components:
  the card is the existing approval card style, the tag an existing badge.

## 5. Later, if wanted

- One status bar line: "2 running · 1 needs you · next release-notes 17:00".
- A running automation as a Live Activity with its step progress.
- `confirm` with choices instead of Allow and Deny.

## Phases

1. Origin tag on desktop (Herdr 2 label, Herdr 1 join through
   `RunSummary.agent_panes`, filter). Small; its only report change is that
   optional list.
2. Needs-you items on desktop, with `approved_before`.
3. `confirm` in the daemon, `confirms`/`confirm` commands, desktop card and
   notification.
4. Phone card, push actions, and tag.
5. The later items, each on its own.

Each phase ships on its own, and `report::PROTOCOL` stays 1. A newer
desktop reads an older daemon because every new report field is optional
with a default. An older desktop reads a newer daemon because report
structs accept unknown fields and no report enum gains a value. A script
using `confirm` is refused as invalid by an older daemon rather than
misread.

## Tests

- `RunLabel` round trip, including script names with hyphens.
- Sidebar and Overview rows show the chip for a labelled Herdr 2 terminal
  and for a Herdr 1 pane matched through a run step, and not for others.
- `needs_you` covers each cause; an older status without `approved_before`,
  `agent_panes`, or `waiting` still loads, and a status with them still loads
  into the current report types (fixture of each direction).
- Plan text and both outcomes for `confirm`, with and without `check`.
- The runner: allow continues, deny stops, timeout stops, stop during the
  wait ends the run, and an answer with a stale `id` is refused.
- `confirm --allow` is refused with either pane variable set.
- Remote-control: an answer from a phone is collected once; a second answer
  gets "already answered".

## Open questions

- `confirm` or `ask`? `ask` reads better if choices come later.
- Should a confirm also reach the agent's own chat, when the run started
  one, or only the Overview and the phone?
- Should the timeout pause the script, as three failures do, or only end the
  run?
