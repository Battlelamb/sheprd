# Plan: the queue, a local merge train for many agents

**Design only; nothing here is built.**

Start with the [implementation plan](queue-implementation.md) for the
proposed PR sequence, virtual pods, shared test service and rollout gates.
This document preserves the original merge train design.

**North star: work faster and merge faster in a world of many agents,
using less compute.** Every part of this plan is judged on three measures:

| Measure | Baseline, Dec 11–12, 2026 | Proposed target |
| --- | --- | --- |
| Merge faster: pull request opened → merged | 2.8 h median, 19.5 h p90 | under 1 h median |
| Work faster: an agent learns its change is broken | 26.8 min median CI run, plus about 15 min waiting for a Linux ARM runner | Linux failures back in under 10 min |
| Less compute: runner minutes per merged pull request | 607 | under 250 |

The queue lands the work of many agents at once with one build and one full
test run per group, keeps one pull request per feature for review, and
sends failures back to the agent that caused them. It runs mostly
unattended, and asks the person only for decisions it cannot make.

Every number below can be recomputed: the raw data (every run and job of
the window, and the pull requests) and `analyze.py` are in
`docs/queue-briefings/data/`, whose README defines each number. The
briefings in `docs/queue-briefings/` explain the reasoning; briefing 0 lists
each number with its source.

## Why

Measured on Dec 11–12, 2026 (1,644 Actions runs with every job of every
attempt, 154 pull requests, 112 merged):

- 68,015 runner-minutes in two days. Pull request runs used 38,162 of them,
  CI and Nix pushes to `main` 14,149, releases and mobile pushes 10,349.
- 53.5% of pull request CI runs (209 of 391) were cancelled by a newer
  push: 135 branches pushed 404 commits, about 3 each. Those cancelled runs
  used 19,452 runner-minutes, 29% of all runner time, and nobody read them.
- Of 43 failed CI runs, 30 (70%) also failed on Linux, 8 failed only on
  macOS or Windows (6 with a macOS job, 3 with a Windows job), and 5 failed
  only in checkout or install steps.
- Tests failed most: 20 of the failed runs had a failing test step, 11 a
  clippy step, 4 formatting.
- Open pull requests overlap: 29 of the 31 open on Dec 12 share a module
  with another, even with the 16 most shared modules left out. 697 of the
  3,711 pairs open at the same time changed the same file, most often
  `docs/cli.md` (141 pairs) and the two mobile READMEs (about 85 each),
  where most changes add one or two lines at the same place. The pairs on
  `crates/sheprd-gpui/src/worktree_scripts/chat.rs` (161) are not real
  contention: 18 of its 19 pull requests made the identical change.
- `sheprd-gpui` holds 908,599 of the workspace's 1,571,177 lines of Rust
  and 10,286 of its 19,173 test attributes; 103 of the 154 pull requests
  changed one of its modules, 3 modules at the median.
- On one developer computer, a worktree's 40 GB `target/` was 24 GB
  `incremental/`, 7.2 GB rlibs (three 850 MB `sheprd-gpui` rlibs, one per
  feature set), and 4.3 GB of binaries; nine worktrees held 229 GB.

So most of the cost is building the same code again and again, and testing
every push on every platform. Most failures show up on Linux.

The model in `analyze.py` (24 groups for the 112 merges, 1.5 runs per
group, one nightly run a day; each run costs the measured 339 runner-minutes
of a full-matrix CI run plus 26 for the iOS and Android checks every train
needs; releases unchanged) brings the window from 68,015 to 27,272
runner-minutes, 60% less, or 244 per merged pull request. Compute in the
local check slots is not counted.

## Goals

- One build and one full test run per **group** of changes, not per push.
- Every feature still lands as its own pull request: its diff, reviews,
  Greptile score, checks, and the agent chat that wrote it stay reviewable
  later.
- Failures go back to the agent that caused them within minutes, as a prompt
  in its pane, with the failing test, a trimmed log, and the suspected file.
- Automatic by default. The person sees an inbox item only for a choice the
  queue cannot make.
- Use the Mac minis' runners (`docs/self-hosted-runners.md`) and this
  computer, and keep hosted runner time to nightly runs and releases.

Not goals: replacing GitHub as the review record; changing Herdr; merging
pull requests from forks (they keep today's CI and review path).

## Decisions

| Question | Decision |
| --- | --- |
| Branches | `dev` and `main`. Agent pull requests target `dev`. A group lands on `dev` after the full Linux suite passes; `dev` fast-forwards to `main` after every platform passes. Releases are cut from `main` only. |
| Pull request CI | None on agent pull requests: they stay drafts, which every workflow already skips (`ci.yml`'s `zizmor` and `commits` gates, and the `draft != true` check in `android`, `ios`, `nix`, `supply-chain`, `updater`, and both relay image workflows). |
| Evidence on a pull request | Commit statuses posted by the queue daemon from checks it ran itself, never an agent's claim: `sheprd/local/lint`, `sheprd/local/clippy`, `sheprd/local/cross`, `sheprd/local/tests`, and `sheprd/confidence`. Each names the head SHA and tree hash it checked. They are posted by a queue GitHub App whose key agents cannot read (see "Safety and bounds"), and the rulesets require that app as the statuses' source. |
| Logs | Stay on the computer that ran them, as terminal output may be private. GitHub gets a summary and the names of failing tests; the rail links to the full log. |
| Where checks build | **Check slots**: two or three persistent checkouts on this computer, each with its own warm `target/`, that switch to the branch under test. Agent worktrees run `cargo check` only. Never one `target/` for several worktrees: workspace crates get the same artifact hash in each (repo memory records a stale test binary run this way), and Cargo's build lock would make them build one at a time. |
| Groups | By tag: agents started together on one theme share a tag and form one group. Otherwise by area. A group is a review unit and decides which platforms run early. The code is one connected component, so groups do not build in parallel: they land through one train. |
| Group size and timing | Adaptive, not fixed: the queue fills a group until its predicted chance of passing falls to a target, and cuts it early or late from how many agents are still working, how loaded this computer is, and how busy the runners are (see "Adapting to load"). |
| The same commit on several branches | Counted once: the queue compares patch IDs (`git patch-id`), so a commit two branches both carry is neither merged twice nor blamed twice. |
| Pods | Several agents share one worktree, one tab each, coordinated by `sheprd lock`; Sheprd suggests pods when worktrees overlap (see "Suggesting pods"). Each commit carries a `Sheprd-Feature:` trailer and touches only paths its agent holds. The queue cuts one pull request per feature out of the pod branch. A pod's checks run in its own check slot, a separate checkout pinned to the pod's candidate commit and kept warm between cuts, never in the worktree agents are editing. |
| Finding the culprit | Merge conflict while building the group; then crate and module ownership of the failing test; then splitting the group on the warm build. A test that fails only together with another change goes to both agents, naming the other. |
| Mechanical failures | Fixed on the group branch by a fixer agent the queue starts (formatting, `clippy --fix`, conflicts in one-entry-per-file folders); only failures that need a real code change go back to the feature's agent. |
| Flakes | Retried once. A quarantine list, seeded from the flaky tests repo memory names; a quarantined test never counts against a pull request. |
| Landing | Each feature lands as its own `--no-ff` merge commit (`Merge pull request #N`), so GitHub marks it merged once it reaches `dev`, and commit subjects keep producing release notes. Never squash a group. |
| A failure at `main` | The queue reverts only the culprit's merge on `dev`, reopens the work to its agent as a new pull request, and moves `dev` on without it. |
| Provenance | A note in `refs/notes/queue` on every merge commit: group, pod, base, which checks and tests ran, their results, the confidence score, and a link to the agent's chat in the Library. |
| Where slow checks run | Chosen by how often each check catches something no earlier check caught, per area, learned from every run (see "Staging checks"). |
| Confidence | A score per pull request: at or above the auto threshold it joins the next group; in the gray zone it goes to the inbox; below it goes back to its agent. Weights are calibrated against actual results at `dev` and `main`. |
| Where it runs | In the `sheprd-automate` daemon, so it keeps going when Sheprd's window is closed. It already polls pull requests through `gh`, starts agents, and keeps state in SQLite. |

## The train

```text
agent worktree or pod        draft PR to dev, cargo check only, no CI
        │
check slot (this computer)   lint, clippy × feature sets, cross-target check,
        │                    tests chosen from the changes → statuses, rail, score
        │  score ≥ auto threshold (or the person's choice in the inbox)
group branch train/<tag>-N   --no-ff merge per PR; conflicts go back at once;
        │                    fixer agent for mechanical failures
dev                          full Linux suite on a slot and the Linux runners;
        │                    green → fast-forward dev, PRs show as merged
main candidate               ci.yml full matrix on the Mac minis' VMs, Windows,
        │                    iOS, Android, at most hourly
main                         green → fast-forward main; red → revert culprit on dev
```

While group N runs its `dev` stage, group N+1 builds on top of it in another
slot. A red group N drops its culprit and rebuilds N+1 without it.

## Adapting to load

The queue never runs on fixed numbers alone. Every few seconds it reads:

- **Ready work:** pull requests submitted and checked, each with its score.
- **Agents still working:** chats in a `working` state whose branches target
  `dev`, and how long that agent's earlier submissions took, from the
  queue's history.
- **This computer:** CPU and memory load (`sysinfo`, already a dependency
  of `sheprd-automate`), and how many `cargo` and `rustc` processes agents
  are running.
- **Runners:** queued and running jobs on the self-hosted runners, from the
  Actions API.
- **Failure rates:** each stage's recent pass rate, per area.

From those it decides:

| Decision | Rule |
| --- | --- |
| How many PRs go in a group | Add ready pull requests, highest score first, while the group's predicted chance of passing first time (the product of their scores) stays at or above `queue.group_pass` (default 0.5). At a 13% failure rate per pull request that is 4; at 5%, 13; at 2%, 34. `queue.max_group` stays a hard ceiling. |
| When to cut a group | At once when a slot is idle and something is ready: the train never waits with free capacity. When every slot is busy, keep filling. When agents are working on the same tag and the median one finishes within `queue.wait_for_agents` (default 10 minutes), wait for them so the theme lands together. |
| How many slots run | From the cores and memory left after the agents' own builds: up to `queue.slots`, fewer while agents compile, with `nice` priority so the person's window stays responsive. Each slot's `-j` follows the same budget. |
| How far to build ahead | Group N+1 is built on group N only while N's predicted chance of passing is at least 0.7; otherwise the slot waits rather than build on a likely failure. |
| Risky pull requests | A pull request scoring under `queue.auto` that the person lands from the inbox goes in a group of its own, so it cannot fail others. |
| When `main` runs | When the runners are idle and `dev` is ahead of `main`, at most every `queue.main_interval`; while they are busy, `dev` keeps collecting groups and the next run covers them all. |
| Priority | A `hotfix` tag skips ahead of waiting groups and runs alone. |

The board shows each decision's reason ("waiting 4 min for 3 mobile agents",
"1 slot: agents are compiling"), and the person can override any of them.

## Stages

### 1. Agent pull requests

The agent opens a draft against `dev`, runs `cargo check` on what it
touched, and pushes. It never marks the pull request ready. The queue picks
up a branch when its agent says it is done (`sheprd-automate queue submit`,
which the agent prompt and the Tasks view call), not on every push.

### 2. Check slots and evidence

A slot is a checkout under the queue's state directory with its own
`target/`, never cleaned. Checking a branch means `git switch` in the slot
and building there, so third-party crates and every unchanged workspace crate
stay built. A slot runs one job at a time at full parallelism; the queue
schedules jobs across slots. `CARGO_INCREMENTAL` stays on in slots, which
rebuild the same crates many times a day, and off on CI runners.

What a slot runs, in order, stopping at the first failure:

| Status | Runs | Notes |
| --- | --- | --- |
| `sheprd/local/lint` | `cargo fmt --check`, `just check-file-size`, `check-sorted`, `check-i18n`, `check-mobile-tokens` | seconds |
| `sheprd/local/clippy` | clippy on the touched crates and their direct dependents, with default, no default, and all features | failed in 11 of 43 failed CI runs |
| `sheprd/local/cross` | `cargo check --target aarch64-apple-darwin` and `x86_64-pc-windows-gnu` from Linux, with stub C compilers | catches `cfg`-gated compile errors without a Mac |
| `sheprd/local/tests` | tests chosen from the changes (below) | e.g. "1,412 of 19,172 · 3m10s" |
| `sheprd/confidence` | the score as the description | `success` at or above the auto threshold |

A new push makes every status for the old head stale. The daemon posts
statuses only for checks it ran, on the exact head SHA.

### Choosing tests

1. **Crates.** `cargo nextest run -E 'rdeps(<crate>)'` for every changed
   crate except `sheprd-gpui`.
2. **`sheprd-gpui` modules.** Crate-level selection would run all 10,285 of
   its tests. A changed `src/<module>/**` selects `test(/^<module>::/)` and
   the modules that `use` it. A typical pull request touches 2–3 of 80
   modules; the largest, `chat`, has 1,209 tests.
3. **Coverage map.** A nightly run with per-test coverage maps files to
   tests and replaces step 2 when it exists.
4. **Always:** tests that failed in the last week and tests in the changed
   files.

Selection is a heuristic, so the `dev` stage always runs the full Linux
suite, and the score counts what was skipped.

### 3. Groups and pods

A group branch starts from `dev` (or from the group still being checked,
when the queue is building ahead) and merges each ready pull request with
`--no-ff`, oldest first. A conflict sends that pull request back at once,
with the conflicting files and the pull request it conflicts with, and the
group continues without it.

Group size and timing adapt to load (see "Adapting to load"), within
`queue.max_group` pull requests (default 24).

**Pods.** A pod is a worktree several agents share, started with one tag.
Each agent claims what it edits with `sheprd lock claim` (the agent hooks do
this before each edit; `sheprd lock` already detects deadlocks and
coordinates Git writes across tabs). The queue installs a `commit-msg` hook
in the pod that refuses a commit without a `Sheprd-Feature:` trailer, or one
touching a path another agent holds. To cut pull requests, the queue groups
the pod's commits by trailer and cherry-picks each feature onto `dev`: an
independent pull request when it applies alone, a stacked one when it needs
another feature first. Each cut pull request then needs only a check that it
applies and compiles; the pod branch was tested as a whole.

**Who commits what.** Agents in a pod share one branch, one working tree
and one Git index, so one agent's `git add -A` would sweep up another's
half-done work. Sheprd keeps a **pod ledger**: for each agent, the paths and
hunks it holds, has changed but not committed, and has committed. It is
built from lock claims, the edits the agent hooks see, the work journal,
and a `Sheprd-Agent:` trailer beside `Sheprd-Feature:` on every commit.

- **Commit only your own.** `sheprd pod commit` stages only the hunks the
  ledger gives the calling agent (`git apply --cached` of those hunks), so
  another agent's uncommitted work stays out. The pod's `pre-commit` hook
  covers agents that run `git commit` themselves: a commit holding another
  agent's hunk is refused, naming the owner. Commits are serialised by the
  Git-write coordination `sheprd lock` already has.
- **Know before editing.** Before an agent edits a file, its hook returns
  what other agents committed there since it last looked, what they hold,
  and which functions they changed, so it builds on their work instead of
  redoing it.
- **Overlap at three levels, not just paths.** The same path is a lock
  conflict. The same function or type (from hunk headers, or tree-sitter
  where a language has a grammar) asks the two agents to agree who takes
  it, the earlier holder by default. A dependency, such as a signature
  another agent's uncommitted code calls, tells that agent now rather than
  at the next build (the API-change warning in briefing 7).
- **Hand-offs.** An agent that needs a held file asks through Sheprd; the
  holder finishes its hunk, commits and releases, and `lock --wait` wakes
  the waiting agent.
- **Unowned changes.** A hunk nobody claimed (a formatter, the person, an
  agent without hooks) goes to the agent whose tool call wrote it,
  according to the journal; when the journal cannot tell, the pod panel
  asks the person.
- **Rewrites keep authorship.** When the queue reorders or cuts commits,
  `Sheprd-Agent:` travels with them, so the ledger stays right.

The pod panel shows each agent's commits, uncommitted hunks and holds on
one timeline, with overlaps marked.

A build error in a pod names a file; the lock says who holds it, and the
error goes to that agent. Keep pods to five to eight agents, and split the
hot files first (see "Splitting the hot files").

### 4. `dev`

The group runs the full Linux suite, both feature sets, in its slot, and the
Ubuntu runners take the other architecture. Green fast-forwards `dev` to the
group, which marks each of its pull requests merged. Red finds the culprit
(below), drops it, and runs again without it.

### 5. `main`

At most once per `queue.main_interval` (default one hour), the queue pushes
`dev`'s head to `train/main` and `ci.yml` runs every platform there: the Mac
minis' macOS VMs, Windows, iOS, and Android. Green fast-forwards `main`. Red
finds the culprit among the groups since the last `main`, reverts its merge
on `dev` (`Revert "…"` with the original subject), sends it back to its
agent, and runs again. A test known to be flaky on that platform is retried
first.

Setup, all in phase 3:

- `ci.yml`: add `train/main` to the `push` branches, and add
  `github.ref == 'refs/heads/train/main'` beside `refs/heads/main` in each
  job's `if:` gate. Those gates also require pushes by `penso`; the queue
  pushes `train/main` as the person, so they still hold.
- `ios.yml` and `android.yml`: add `train/main` to their `push` branches
  and drop their path filters for it, so every train gets both apps' tests.
  Their publishing jobs (`testflight`, `publish`, `play-internal`,
  `play-alpha`) keep their `refs/heads/main` gate and never run on a train.
- `main`'s own push run becomes redundant for commits the train already
  verified. Keep a nightly full run on `main`.

## Finding the culprit

1. **Conflicts**, while building the group: known at once.
2. **Ownership.** nextest's JUnit report names each failing test's binary
   and path. Map it to a crate, or to a `sheprd-gpui` module, and compare
   with the files each pull request changed and their reverse dependencies.
   One owner is the culprit.
3. **Splitting.** Rerun only the failing tests on half the group in a warm
   slot, and keep halving. A group of 12 needs at most four rounds of
   seconds each.
4. **Interactions.** When every half passes and the whole fails, the last
   pair to meet is reported to both agents.

The report a culprit's agent receives, as a prompt in its pane through
`sheprd chat`, and as a pull request comment without the log:

```text
queue: #2321 failed in train/mobile-9 (dev, Linux)
test: sheprd-remote-control web::tests::tabs_follow_the_viewer
suspected: crates/sheprd-remote-control/src/web.rs (only this PR changed it)
log: <local path, 40 lines around the failure>
next: push a fix to this branch; the queue checks it again
```

## Staging checks

For each check (a job and step in `ci.yml`, or a slot check), the queue
records each run's result and whether a failure was **unique**: no check at
an earlier stage failed for that change. A check runs at the earliest stage
where it pays off:

| Check | Failed runs, Dec 11–12 | Stage |
| --- | --- | --- |
| Clippy feature combinations | 11 failed runs | slot |
| fmt, file size, keep-sorted, Fluent | 6 (fmt 4, file size 2) | slot |
| Linux tests | 20 (30 runs failed on Linux in all) | slot (selected), `dev` (full) |
| macOS tests | 6 | `main`; `dev` when the change touches an area where macOS failed in 30 days |
| Windows check and native GUI | 3 | `main` |
| Release-mode performance budget | 1 | nightly, once 30 days show it catches nothing earlier stages miss |
| Windows ARM, macOS all features | 3 and 4 | `main` for now; this snapshot cannot tell whether they caught anything the other legs missed |

The numbers above count failed runs, not unique catches: two days cannot
show which failures only one check would have found. The queue records
that from now on. A check that catches nothing unique in 30 days moves one stage later; one
that misses a failure a later stage catches moves back. Two days is a small
sample; these numbers seed the table and nothing more.

## Confidence score

An estimate of the chance a pull request passes the next stage. It starts
from the measured pass rate of the stage and adds evidence: the slot checks
that passed, the share of changed modules whose tests ran, whether it
touches a hub module, unique failures in its areas on platforms not yet run,
its size, and the review score. Every term shows in the rail.

| Score | What happens |
| --- | --- |
| ≥ `queue.auto` (default 0.88) | joins the next group |
| between `queue.ask` (0.70) and `queue.auto` | goes to the inbox: land, run more checks, or send back |
| < `queue.ask` | goes back to its agent with the reasons |

After each run the queue compares predicted with actual results and refits
the weights (logistic regression over the recorded terms). Until it has 200
results, it uses fixed starting weights and shows "uncalibrated".

## Splitting the hot files

Most changes to these files add a line or a section at the same place, so
any two of them conflict. Each file gets a layout where a new entry is a
new file or a line Git can merge on its own:

| File | Today | Split |
| --- | --- | --- |
| `docs/cli.md` | 1,379 lines; 26 of the 154 pull requests changed it, often by 1 line | One file per command group under `docs/cli/` (`worktrees-and-agents.md`, `settings-and-services.md`, `fleet.md`, …, about 25); `docs/cli.md` keeps the introduction, options and output, and an index. Large groups split again per command. |
| `android/README.md` | 129 lines; 21 of the 154 pull requests, most adding 1–2 bullets at the top of "Highlights" | The highlights move to `android/HIGHLIGHTS.md`, one bullet per line, with `merge=union` in `.gitattributes`, so two new bullets both land. The queue merges with Git locally, so the attribute applies. |
| `ios/README.md` | 782 lines, 22 sections; 17 of the 154 pull requests, most adding 1–3 lines | The same highlights file for iOS; long sections (push relay, Live Activity, sealed alerts) move to `ios/docs/<topic>.md`, linked from the README. |
| `crates/sheprd-gpui/src/control/client/help.rs` | The CLI help registry; 4 of the 10 worktrees open on Dec 12 changed it | One help file per command group, next to the command's code. |
| `crates/sheprd-gpui/src/worktree_scripts/chat.rs` | 177 lines | No split: its overlap came from one commit carried by 19 branches. Patch IDs handle that case. |

`crates/sheprd-remote-control/src/web.rs` (19 pull requests adding 6–15
lines each) is the next candidate once the queue's conflict counts confirm
it. Each split is its own pull request, links checked, with no other
change.

## Suggesting pods

Sheprd suggests a pod when several worktrees are really one piece of work,
to the person and to the agents (through the chat note, and
`sheprd-automate queue pod suggest`). On Dec 12, two of the ten open
worktrees, `worktree/lucky-cloud-830c` and `design/mobile-mcp-management`,
changed 59 of the same files (Android MCP settings): very likely the same
work twice, which the queue would only have found at merge time.

| Signal | Weight |
| --- | --- |
| Changed files shared between worktrees, committed or not, refreshed as agents edit | strong |
| `sheprd lock` claims overlapping across checkouts (`sheprd lock list --all`) | strong |
| The same tag, or agents the person started together on one theme | strong |
| Started close together from similar prompts | medium |
| Files the prompt names and modules the agent has read, before any edit | medium |
| Registry files from "Splitting the hot files" | ignored: split, not pooled |

**Across hosts.** Worktrees of one repository often run on different
computers: this one, the Mac minis, cloud machines. Detection reads every
connected host, not just this one, so two agents on two computers doing the
same work are caught as early as two on one. A repository is matched by its
root commit and remote URL, not its path.

**The work journal.** Detection reads a journal, not live scans. Traces
already keeps one: a per-host database with a replica identity and an
ordered change journal, replicated over existing host connections, with
agent sessions' prompts and tool calls (see [Traces](traces.md)). The plan
adds work events to the same journal and replication:

| Event | Carries |
| --- | --- |
| Worktree created or removed | Repository identity, branch, host, the chat and agent started in it |
| Files changed | Paths and a hash of each file's diff, committed or not; never contents |
| Lock claimed or released | Paths and owner |
| Commit, push, pull request | `git patch-id`, `Sheprd-Feature:` trailer, number |
| Queue result | Group, stage, pass or fail, culprit |

Agent sessions already in Traces add the files each agent has read and its
first prompt, so overlap shows **before any edit**. The journal answers
more than pods: why a group failed, which agent touched a file, what ran
where. It stays private to the person's hosts like Traces today, keeps
paths and hashes rather than code or terminal output, and is bounded by age.

**At launch** and **while they work**: starting several agents on one theme
offers a pod instead of separate worktrees; overlap past a threshold offers
to merge them. The suggestion names the shared files and the hosts, and
offers Make a pod, Compare, and Not now. Agents may suggest; only the
person accepts.

A pod is one worktree with **one tab per agent**, so the person can steer
each one; its side panel shows each agent's feature, the locks it holds,
the build, and the next cut.

Merging worktrees into a pod is one action, **Make a pod**, and keeps every
agent's conversation:

1. The worktree with more work becomes the pod; on another host, the person
   picks which host keeps it.
2. Each other agent finishes its current turn. Its session is moved, not
   restarted: Claude keeps sessions per folder, so Sheprd copies the session
   file into the pod folder's project directory (and to the pod's host)
   before `sheprd-acp --resume`; Codex resumes by id; agents with ACP
   `session/load` load it. The chat reopens as a tab in the pod with its
   full history. An agent that cannot resume starts a new session that
   opens with a link to the old one, which stays readable in Traces.
3. The other branch's commits are cherry-picked onto the pod branch with
   their `Sheprd-Feature:` trailer added; uncommitted changes are committed
   first, and a branch on another host is pushed or bundled over the host
   connection. A conflict stops the merge and asks.
4. Each agent claims what it was editing.
5. The emptied worktree is kept until the moved chats have resumed, then
   offered for deletion; its pull request, if any, is closed in favour of
   the pod's. `queue undo` restores the worktrees, branches and chats.

## Ideas from other version control systems

Sheprd stays a Git client: GitHub, reviewers, and agents see ordinary
branches. These ideas carry over:

| From | Idea | In the queue and pods |
| --- | --- | --- |
| GitButler | Several branches applied in one directory; Claude Code hooks put each session's edits on its own branch; `but absorb` | The closest existing design to pods. Our lock hooks already assign by session; add **hunk-level routing by lock owner**, so two agents can share a file. GitButler leaves two agents on one hunk unresolved; locks cover it. |
| jj | Change IDs that survive rewrites; a lock-free operation log with undo; conflicts stored in commits; megamerge with `jj absorb` | A `Sheprd-Change:` trailer per commit, so the queue follows a feature through rebases; a queue **operation log** of every ref it moves, with undo; cutting features in a scratch checkout so a conflict never stops the pod. |
| Sapling | Stacks of draft commits; `sl follow` moves a worktree to a commit's newest version, keeping uncommitted changes | **Follow**: when the queue rewrites a pod's feature, the agents move to the new commits without losing their work. |
| Mercurial | Obsolescence markers ("X' replaces X"); phases (secret, draft, public); `hg absorb` | The queue records successors in `refs/notes/queue`; nothing past `dev` is ever rewritten. |

**jj as an option, not the default.** In a colocated repository Git keeps
working, but jj does not support Git worktrees (it has its own
workspaces), leaves Git on a detached HEAD, ignores Git's index, and shows
conflicted commits to Git as `.jjconflict-*` folders. Several processes
snapshotting one jj working copy is not documented. A phase 3 spike: a pod
as a jj repository with one jj workspace per agent and a megamerge of their
streams, against one Git worktree with locks. If it holds up, Sheprd
offers jj-backed pods where jj is installed.

## The person's part

Sheprd shows the queue in the orchestrator's sections, beside Pull
requests:

- **Board.** Checking, Ready, the group on `dev`, the candidate on `main`,
  and what landed today, with each pull request's score.
- **Inbox.** Only what needs a decision: a score in the gray zone, a split
  that could not separate two pull requests, a proposed revert, a conflict
  with two plausible resolutions. Each item names its choices.
- **Rail.** Each pull request's chat rail shows its statuses, score and
  terms, and where it is in the train.
- **Trains.** Every group's history: its pull requests, diffs, checks,
  notes, reverts, and the agents' chats.
- **Policy.** Thresholds, group size and interval, `main` interval, which
  platforms run early, and a pause switch.
- **Phones.** The train in flight as a Live Activity; inbox items as
  notifications.

## Command line

`sheprd-automate queue`, following the CLI contract: every command takes
`--json`, and the help and `docs/cli.md` change with it.

| Command | Does |
| --- | --- |
| `queue submit [PR|BRANCH] [--tag TAG]` | Ask the queue to check and land a pull request |
| `queue status [--json]` | The board: slots, groups, `dev`, `main`, the inbox |
| `queue show PR|GROUP` | One pull request's or group's checks, score, and history |
| `queue decide ITEM CHOICE` | Answer an inbox item |
| `queue pause` / `queue resume` | Stop taking new groups; running stages finish |
| `queue pod create TAG --agents N` | A shared worktree for N agents, with the commit hook |
| `queue pod suggest [--json]` | Worktrees on every connected host that should be pods, with the shared files, hosts and reason |
| `queue pod merge [HOST:]WORKTREE...` | Merge worktrees, on any connected host, into one pod, moving each chat with its history (asks the person in Sheprd) |
| `queue undo [OPERATION]` | Put back the refs an operation of the queue moved |
| `queue log [--since DATE]` | Landed groups and their pull requests, from the notes |

## Configuration

A `[queue]` table: `enabled`, `slots` (at most, default 3), `max_group`
(24), `group_pass` (0.5), `wait_for_agents` (10m), `main_interval` (1h),
`auto` (0.88), `ask` (0.70), `dev_branch` (`dev`), `main_branch` (`main`).
These are bounds and targets; the queue adapts within them. Changing one
applies to the next group.

## State

SQLite in the daemon's state directory: pull requests and their head SHAs,
checks and results per SHA, groups and their members, slot leases, inbox
items, the check staging table, score terms and outcomes. Notes on merge
commits are the durable record; the database can be rebuilt from them and
from GitHub, except for score history.

## Safety and bounds

- The queue never force-pushes `dev` or `main`; it only fast-forwards them
  or adds commits (merges and reverts). A rejected push stops the train and
  asks.
- `dev` and `main` are protected by rulesets that require the queue's
  statuses. GitHub applies required status checks to pushes, so the queue
  can fast-forward without a bypass; confirm this in phase 0.
- Only checks the daemon ran produce statuses. Agents already hold the
  person's GitHub CLI credentials, so a status posted with that token
  proves nothing: an agent could post the same name. The queue's statuses
  come from a **queue GitHub App** instead, and the rulesets on `dev` and
  `main` require each status from that app. The app's private key lives
  where agents and checked code cannot read it: on macOS a keychain item
  whose access list names only the daemon binary; on Linux a separate user
  that runs the daemon. Until that exists, `sheprd/local/*` is a convention
  the rail shows, not a gate.
- Pull requests from forks never enter the queue; they keep today's CI.
- At most `slots` builds at once on this computer, and one job per runner.
- Closing Sheprd's window leaves the daemon running; a running stage
  finishes, and nothing waits on the window.
- Logs and terminal output stay on this computer.

## Phases

| Phase | Builds | Done when |
| --- | --- | --- |
| 0 · Measure | Warm slot build and the full Linux suite on this computer; a warm macOS build on one Mac mini VM; whether a fast-forward to `dev` marks a draft pull request merged; whether the ruleset accepts the fast-forward | Real numbers replace the estimates above |
| 1 · Evidence | Split the hot files; check slots; the queue GitHub App and its statuses; module-level test selection; the rail panel | Every agent pull request shows `sheprd/local/*` and a score |
| 2 · Queue | Groups, `dev`, culprit finding, fixer agent, notes with successors, change trailers, the operation log and undo, inbox, board, CLI | A day of agent pull requests lands without a manual merge |
| 3 · Pods and platforms | Pods, work events in the Traces journal, pod suggestions across hosts, merging worktrees into pods with their sessions, follow; `train/main` on the Mac minis; check staging; nightly runs; the jj spike | `main` stage under ~20 minutes, hosted minutes near zero |
| 4 · Smaller build | Hunk-level routing in pods; one feature set per platform where possible; one test binary per crate; a dylib experiment for test builds; splitting `sheprd-gpui`; the coverage map | A typical pull request checks in under 3 minutes |

## Open questions

- Does GitHub mark a **draft** pull request merged when its head reaches the
  base by a push? If not, the queue marks it ready right before the
  fast-forward, with the CI gate skipping commits that already carry
  `sheprd/queue` statuses.
- Should `sheprd queue` exist as an alias of `sheprd-automate queue`?
- How is a stacked feature cut from a pod reviewed: as a GitHub stack, or
  as one pull request with two features?
- How does the changelog generator treat a merge and its revert in the same
  release?
- Should the journal's work events live in the Traces database, sharing its
  replication, or in a sibling database on the same transport? Traces is
  the default: one journal, one replication path.
- Can Claude resume a session whose file was copied to another folder or
  host without rewriting the `cwd` it records? Test before phase 3; if not,
  Sheprd rewrites the copy's `cwd`, never the original.

## Who had which ideas

Written with Claude (Opus 5.5) in a Sheprd chat in the worktree
`clear-harbor-e9a2`, from Fabien's requests. Ideas other agents add later
carry their own credit.

| Section | Fabien asked for | Claude proposed |
| --- | --- | --- |
| The train, Stages | Merging many agent PRs into one CI run and sending fixes back; PR → group → `dev` → `main`; tags for mobile and desktop | Landing after Linux, with every platform on `train/main`; `--no-ff` groups; provenance notes; never rewriting past `dev` |
| Adapting to load | A queue that adapts to how many PRs and agents are building | Filling groups to a 50% pass chance; cutting by slots, agents and load; build-ahead; `hotfix` |
| Check slots, Choosing tests | Local checks on the PR and rail; tests from the changes; one shared `target/` (asked) | Check slots instead of a shared `target/`; `rdeps()` and module selection; a queue GitHub App for statuses (after a Greptile finding) |
| Staging checks | Slow CI chosen by how often it fails | The staging table and keeping Windows ARM and macOS all-features on `main` until 30 days of data |
| Confidence score | A merge-confidence score in the rail | The logistic model and the 0.88 / 0.70 thresholds |
| Finding the culprit | Each agent learns what to fix | Conflicts, then crate ownership, then splitting the group; the fixer agent; reverting on `dev`; flake retries; `git patch-id` dedupe |
| Splitting the hot files | Approved the split | Which files, and one file per entry |
| Pods, Suggesting pods | Several agents per worktree with `sheprd lock`; knowing which agent commits what so they don't overlap; automatic suggestions with one tab per agent; detection across hosts; a journal like Traces; merging without losing session history | Feature trailers and one PR per feature; the pod ledger, own-hunk commits, and overlap by path, symbol and dependency; the signals; the work events; moving each agent's session; pinned pod check slots (after a Greptile finding) |
| Ideas from other version control systems | Learning from Mercurial, GitButler, Sapling, Meta and jj while keeping Git | Change IDs, the operation log with undo, follow, phases, hunk routing; jj as an opt-in spike only |
| Why, North star | The north star; every source; checkable numbers | The data snapshot, `analyze.py`, the savings model |
| Hardware | Using the four Mac minis; splitting crates or prebuilt libraries | Using the minis' existing Tart runners as they are; build-shrinking steps |
