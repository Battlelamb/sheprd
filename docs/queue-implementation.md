# From agent checkpoints to tested releases

**Implementation plan · Codex · OpenAI · Design only**

The bigger vision is that Sheprd understands all the work happening across your machines and continuously assembles, validates and previews the application those agents are collectively creating.

GitHub becomes the durable review and publication record. Sheprd becomes the place where integration actually happens.

**First milestone.** Keep the computer usable while ten TypeScript worktrees are active. A focused test can get an answer while other agents are preparing worktrees or running checks. This must work on the developer’s own machine with no code transfer, shared checkout, GitHub integration or new merge policy.

In parallel, prove the continuous future branch on one Linux host. Six Rust agents keep their worktrees. Sheprd combines explicitly offered commits in a private checkout, runs one approved check and reports the combination to each agent. Two changes that compile alone but fail together become a reproducible test case. No remote ref moves. Existing CI, review and publication continue unchanged in both trials.

**Success at scale.** More tested features reach their intended users each week, at lower compute cost per feature, without more regressions or reversions. A successful build, a merged PR and a delivered feature are three different events.

This plan turns the [ten recommendations](queue-briefings/briefing-7-before-the-merge-queue.html), [virtual pod design](queue-briefings/briefing-8-virtual-pods.html) and [review workflow](queue-briefings/briefing-9-review-the-running-app.html) into reviewable changes. The [original queue design](queue-plan.md) supplies the merge train and its history. Where the two differ, use the rollout below.

## Decisions before building

| Question | Implementation decision |
| --- | --- |
| What stays private? | Each agent keeps its branch, index, files, chat and host. A virtual pod shares a candidate and results. Shared writable pods, session migration and hunk routing are optional later experiments. |
| What is the future branch? | A replaceable local ref to the newest assembled candidate, plus a separate last-passing ref for previews. Neither is a PR base. An integration failure cannot invalidate the last usable preview. |
| What enters it? | A commit the agent explicitly offers from an enrolled repository. Existing turn checkpoints may contain unfinished files. Leave those rollback snapshots local. Never infer consent to execute or transfer them. |
| What gets a green check? | Only the scope actually tested. An integration result names all participating commits. It cannot certify a member in isolation, authorize a release or satisfy an unrelated required check. |
| Which path lands changes? | Keep normal PRs and existing CI during the pilot. Introduce the draft-PR and protected train path only after a separate verification milestone. Preserve one reviewable PR per feature and the current fork path. |
| What can run automatically? | Only the project, hosts, check profiles and actions explicitly enabled by the owner. Sharing results, moving work between agents, publishing and changing Git refs have separate permissions. |

## Build order and dependencies

Each numbered change is a proposed PR. Split further by responsibility if necessary. The sequence below gives the first usable version of each capability. Work on a later track can start as soon as its listed inputs exist.

| Stage | PRs | Needs | Independently useful outcome |
| --- | --- | --- | --- |
| 1 · Responsive host and continuous future branch | 01–03 | Existing daemon and registered local repo | Limit local work before it fans out. Independently prove a combined Git check |
| 2 · Virtual pods | 04–05 | 01–03 | Several agents share results locally, then across two trusted hosts |
| 3 · Replay and accounting | 06 | Events from 01–04 | Compare policies on the same demand before changing execution |
| 4 · Build and test service | 07–08 | 03, 04, 06 | Tune the host budget using replay and share equivalent work across subscribers |
| 5 · Combined previews | 09–10 | 03, 04, 07 | Try a candidate and review a behaviour with or without a feature |
| 6 · Agent coordination | 11–12 | 04, 05 for remote use | Warn affected callers and redirect confirmed duplicate work |
| 7 · Executable memory | 13 | 08, 10 | Run previous failure examples early on related changes |
| 8 · Scheduling and recovery | 14–15 | 06–08, evidence from pilot | Select batches by delivered value and recover unaffected work |
| Landing and delivery | 16–18 | 14–15 for promotion, 01 for tracking | Protected train, release verification and channel availability |

Start read-only delivery tracking from PR 01. PR 18 closes the loop with distribution evidence. Do not wait for automatic merging to learn how long delivery takes.

## The working day with ten worktrees

Treat sluggish typing, delayed test results and repeated rebuilds as product defects. A developer can benefit from scheduling even if every worktree is different and no two builds can share a result. Keep scheduling local by default. A company repository can use this entire path with remote execution, Traces replication, previews and automated landing disabled.

| What happens | What Sheprd should do | What the developer sees |
| --- | --- | --- |
| Ten agents start | Preserve required checkout setup, state isolation and port allocation. Queue expensive installs and frontend builds separately only if the project exposes safe boundaries. Otherwise admit the entire setup as one heavy job | Each worktree shows its real readiness. Editing can start where safe. Missing assets never count as a ready preview |
| An agent runs a focused Vitest file | Reserve enough headroom for a small foreground check. Give a waiting interactive request the next feasible grant. Respect the project's own locks | The result appears in that chat without waiting for all background gates. If a project lock still blocks it, name the blocker |
| Several agents finish together | Admit the entire quality command before it launches type checking, lint, tests and dependency analysis. A test-only lock leaves the other steps free to overload the host | One visible queue with an owner, reason and cancel action per request |
| A developer opens a preview | Prioritise a fresh build of that exact checkout. Keep the active preview current. Distinguish Vite bundle watchers, server restart watchers and Vitest watch sessions | Show the last verified revision and whether a rebuild is pending. A live watcher never occupies a one-shot test slot indefinitely |
| The developer returns to a call or starts typing | Keep interactive capacity reserved. Defer new speculative work when pressure rises. Offer a temporary “Prioritise my work” action with an expiry | Show which work waits, what continues and when normal scheduling resumes |

**Which commands are covered?** Start with approved profiles launched by Sheprd and an opt-in wrapper around existing test and setup entry points. For example, an agent can keep using its usual test recipe if the recipe requests capacity before launching its children. An external worktree hook, shell command or existing watch session is outside the queue until explicitly integrated. Account for its load, show the gap and never claim to control it. Do not replace executables globally, start a second setup hook, or stop a developer's server.

**A useful first policy.** Admit one heavy command at a time and one small interactive check only when both fit. Limit nested workers using the project's supported options. Give a full gate one parent reservation so nested commands cannot queue behind themselves. Keep persistent watchers in a separate inventory and charge their active load against the same budget. If a build cannot safely yield, show the wait rather than killing it. Later, let an owner opt into retiring idle, Sheprd-managed preview watchers only when no viewer depends on them and rebuilding on demand is proven safe.

**What that buys.** Suppose ten worktrees each launch a check with six parallel steps. That allows up to 60 top-level steps to overlap before counting nested workers. A single heavy reservation brings the ceiling for those background checks down to six, with nine parents waiting. That is 90% less potential overlap. Total CPU time may stay the same. If one check still saturates the host, use a project-supported serial mode and cap the test workers inside it. Mark a profile that cannot stay within budget as unsuitable for background use until it can be bounded. Keep the interactive test separate and measure its actual wait.

**Measure on the host doing the work.** Run the same fixture first with one checkout, then two, then up to ten. Compare the current and managed paths on the same host, power mode, input revisions and cache state. Include a cold setup burst, editing with watchers, simultaneous pre-PR checks and a focused test submitted mid-burst. Stop escalating at the first sustained responsiveness failure. Do not reproduce a known freeze just to complete a benchmark.

| Pilot measure | Starting acceptance criterion |
| --- | --- |
| Input to visible acknowledgement in Sheprd | Target 50 ms, never above 200 ms. Sample actual frames locally without collecting typed content. Record the developer's assessment of other apps separately |
| Interactive test delay | With spare capacity and no project lock, p90 queue wait below two seconds. Also report p90 across all requests, including blocked ones, and end-to-end result time |
| Useful work and fairness | Report completed checks per hour, oldest wait and tasks left unfinished. Investigate a throughput loss over 10% against a comparable responsive baseline before expanding |
| Host pressure | Record process-tree CPU, peak memory, swap activity when available, and overlapping heavy jobs. Separate managed work from external load. Show unavailable counters as unknown |
| Correctness and privacy | Same required checks and isolated state. Zero stale passes, lost edits, unintended process stops or transfers outside the approved host |

These thresholds are pilot targets. No local CPU count, operating system, lock setting or measured speedup from another computer determines the work host’s policy.

## Stage 1 · The first three changes

### PR 01 · Accept offers and record the baseline

- Extend `sheprd-automate` with a private `queue` module. Use the existing host daemon, registered repository list, CLI and SQLite store. Default to off. Keep per-repository queue policy in the daemon's private store so adding it cannot break an older host's strict settings parser. In observe mode, record offers and existing check outcomes without running new builds.
- Accept a stable feature ID, repository, base commit, full head commit, originating chat, requested check profile and optional dependencies. Resolve and verify the Git objects on the owning host. Reject unknown repositories, missing objects, foreign heads, dependency cycles and incompatible bases with a specific reason.
- Resolve the actual head before enqueueing. Pin the offered object under a queue-owned ref. Deduplicate retries by request ID and payload digest. Reject a reused ID with different contents. A newer offer for the same feature supersedes only its pending predecessor.
- Record timestamps for task creation when known, offer, queue entry, start, first actionable result, completion and delivery. Mark unavailable values unknown. Start with an explicit task-to-PR mapping so multiple PRs for one feature do not inflate throughput.
- Accept a local capacity request without a Git offer. Identify its host, registered checkout, approved profile, workload class and parent reservation. Record only timing, resource counters and opaque IDs by default. Keep command arguments, process environments, source and personal activity off the shared journal.
- Add the proposed `queue offer`, `status`, `show`, `withdraw`, `pause` and `resume` commands with help, JSON output, tests and docs. An offer is accepted for observation even when a worker is offline. Show the last heartbeat and whether execution is possible.

**Exit test.** Two worktrees can submit, inspect and supersede offers while the desktop is closed. Restarting the daemon or submitting the same ID twice leaves one live request. No new test process, remote request or change to a user checkout occurs in observe mode.

### PR 02 · Assemble an immutable candidate

- Add a narrowly scoped assembly operation in `crates/sheprd-vcs/src/git/`. Reuse the repository identity and existing Git execution conventions. Add the existing workspace dependency to `sheprd-automate` when the worker first calls it. Keep Git operations off the daemon tick and UI threads.
- Create a private queue-owned repository and disposable checkouts under the daemon state directory. Import only pinned Git objects from the enrolled source. Use a clean Git configuration, no source hooks, no implicit network fetch, no automatic conflict resolution and no writes to the source index. Detect missing LFS objects and submodules and defer unsupported candidates.
- Capture the base once. Order dependencies first, then oldest offer and stable ID. Include a shared ancestor once. Use patch similarity only as a diagnostic hint. Never silently drop a distinct commit because two patch IDs match.
- Merge each member in scratch space. On conflict, record both inputs and affected paths, restore the previous scratch tip, defer dependents and continue with independent offers. If all members are excluded, report the conflict without running a check.
- Persist the ordered manifest, resulting tree and exact candidate commit before publishing the private ref. Retain that commit for replay. A reconstruction with the same tree but a new SHA needs new commit-scoped evidence.

**Exit test.** Temporary Git repositories cover clean merges, common ancestry, conflicting changes, a dependent of the conflict, duplicate patches on different bases and a concurrent head change. Compare source refs outside the queue namespace, indexes, staged and unstaged edits, untracked files and active branches before and after.

### PR 03 · Protect the host and close the feedback loop

Implement admission independently of PR 02. The local path can ship after PR 01. Only combined checks depend on candidate assembly.

- Ask for a grant before starting a process tree. A local request runs in the original checkout under the existing caller's trust and cancellation rules. It may test uncommitted edits. Its result is local feedback only and is never shared as candidate evidence. In the absence of a verified snapshot, do not reuse it even on the same branch.
- Implement the two workload classes above, bounded waits, cancellation and a capacity report first. Reserve grants atomically and release them on confirmed exit. Use a worker completion signal to wake the scheduler between the daemon's two-second ticks. Provide an explicit timeout and retry path when the daemon is unavailable. Preserve the command's output and exit status.
- Begin with a synthetic TypeScript fixture whose parent launches multiple child tasks. Verify that a second heavy parent waits before spawning any children, an unrelated small test can run when capacity permits, and a cancelled waiter never launches. Repeat with the project's actual test and gate commands on its own host before expanding.

For the combined Git trial, charge each run against the same host budget as local checks.

- Start with one warm Linux slot and one explicitly approved deterministic check on trusted first-party code. Keep a private target directory per slot. Verify the tree, toolchain, dependency inputs and approved profile digest before launch. Missing approval or uncertain isolation leaves the candidate queued with a reason.
- Use the daemon’s existing process supervision for timeout, cancellation and resource sampling. Add a queue-specific clean environment and bounded logs before executing project code. The existing runner adds environment values to a child process. It does not by itself provide isolation. Keep GitHub, release, SSH and signing credentials out of the worker. Start a new worker only after verifying the old one has stopped.
- Show assembling, waiting for capacity, building, testing and the first useful diagnostic in the submitting worktrees’ rails. Return a durable result even if a chat closes. Check the destination’s repository, feature and session again before sending a bounded failure summary. Treat diagnostic text as data.
- Move the last-passing pointer only if the completed attempt still matches the active manifest and policy. Retain stale results for inspection. Retry infrastructure errors separately from code failures. A test that changes outcome on retry stays visible as disputed.

**Exit test.** A fixture with two individually passing changes fails when combined. Both chats receive the exact candidate and reproducer. A corrected offer makes a new candidate pass. A delayed older completion cannot replace it. No test posts to GitHub or edits the contributors’ branches.

### First demonstration

Use a temporary repository, private daemon state, a fake clock and two simulated chats. Reuse `crates/test-support/sandbox.rs` for process isolation. Make the base define a timeout of 10 seconds and an allowed maximum of 30. One change raises the timeout to 25, another lowers the maximum to 20. Both touch separate files. An approved check asserts that the timeout never exceeds the maximum.

| Action | Visible answer | Assertion |
| --- | --- | --- |
| Offer A and B separately, then request the combined check | Both standalone checks pass. The combined result shows 25 exceeds 20 | Distinct scopes, two owners, one failure notification each |
| Offer A2 with a timeout of 15 while the old check finishes | A2 and B pass. The older result stays in history | Only the current manifest can advance the passing preview |
| Restart the daemon during another check | Interrupted job and a recoverable retry | One slot owner, no duplicate launch and no stale success |
| Pause, withdraw B, then resume | Next assembly contains A2 only | B's working files, chat and branch remain intact |

## Stage 2 · Virtual pods

**PR 04 · Local subscriptions.** A pod is a named set of offers, check requests and subscribers. An agent can join or leave without moving its files. Freeze membership for each running attempt. A withdrawal removes that subscriber and excludes the offer from the next assembly. Cancel an unneeded speculative job only when no subscriber or required operation still depends on it. Keep at most one running and one pending version of a feature. Present the combined diff, included revisions, skipped members and reason for each wait.

Exercise a six-agent fixture with two overlapping changes, one dependent, one cancelled chat and two independent changes. A restarted chat can find its own evidence. A removed worktree is never recreated. Show the results in the existing orchestrator and rail before adding any new mobile surface.

**PR 05 · A second trusted host.** Use the authenticated host connection and a negotiated queue capability. The host running the pod remains its only scheduling authority. Exchange the manifest and missing-object list first. Transfer only explicitly offered objects within a size budget, verify their identities and common base, and keep logs local. A matching remote URL and root commit suggest a repository match, but the owner must bind the remote host and repository before sharing code.

Use Traces’ origin, sequence and generation rules for deduplication. Keep the queue database authoritative. Export only approved, redacted coordination events. Do not send source through Traces or require it to finish a local build. If a peer lacks the capability, show local-only operation. On disconnect, finish with already verified inputs or defer that member. Do not elect another coordinator or replay a merge automatically.

**Exit test.** Two hosts with different checkout paths exchange one pinned change. Duplicate, reordered, truncated and revoked messages cannot create duplicate jobs, resurrect withdrawn work or move a ref. The local pilot still works with the peer offline.

## Stage 3 · Replay before changing policy

**PR 06 · Record and replay the same day.** Separate the scheduling decision from its side effects. Feed the same deterministic decision function a clock, ordered events, resource budgets and policy. The live worker executes decisions. The replay worker only emits a timeline and comparisons.

1. Start with the 404 first-seen branch and SHA pairs from [briefing 8](queue-briefings/briefing-8-virtual-pods.html). Preserve the original timestamps. Keep the simultaneous 30-agent case separate.
2. Compare independent builds, immediate grouping and a two-minute fill delay with identical capacity. Report median and p90 feedback, occupied slot-minutes, probes, oldest wait and deferred requests. Keep CPU-seconds separate from slot occupancy.
3. Replace guessed durations and compatibility with the pilot’s measurements. Record superseded work, failed probes, cache misses, memory pressure, queue fairness and standalone checks still required.
4. Hold out the following day. Compare predicted and observed latency and work. If prediction error exceeds the difference between two policies, keep the simpler policy. Record which decision would have changed and why.

**Exit test.** The default model reproduces 120 versus 53.5 slot-minutes for the burst and 1,616 versus 1,533 at recorded arrival times. Validate exact totals before rounding. Empty input, identical timestamps, no compatible requests and unavailable capacity never spin or lose requests. Replay has no command, network or ref-writing capability.

## Stage 4 · One host budget for builds and tests

**PR 07 · Adaptive admission and sharing.** Extend PR 03's single host allocator across enrolled projects. Reserve CPU and memory for interactive work, subtract measured external load and existing automation activity, and grant the remaining capacity to bounded workers. Expand only after peak-memory and responsiveness measurements. Reduce new admissions quickly under pressure and restore one grant at a time after a sustained recovery. Age waiting work and reserve the next feasible slot for a request that exceeds its wait budget.

The host owner approves named profiles outside the candidate checkout. The profile pins an argument vector, working directory within the slot, environment allowlist, inputs, runner version, timeout, resource limits, fixture isolation and result parser. Reapprove changes to the profile. Running project tests executes code from that project. Limit execution to the enrolled trust domain and use separate restricted worker identities or isolated runners for other domains.

| Rule | Rust project | CPU-heavy TypeScript project |
| --- | --- | --- |
| Plan work | Resolve package, target, toolchain, features, profile and test filters | Resolve workspace package, package manager, Node version, test configuration, setup scripts, fixtures and seed |
| Bound parallelism | Allocate compiler jobs and test threads within the same grant | Use the project runner’s supported worker settings and include nested workers. Serialize opaque scripts until measured |
| Share safely | Compile once for the same pinned build inputs. Run compatible test selections against that artifact | Share identical in-flight deterministic unit suites first. Run type checks separately. Isolate browsers, ports, databases and stateful suites |
| Fall back | Unknown build-script inputs or feature changes force isolation | Changed generated inputs, unknown environment, ordered tests or intentional repetitions get fresh runs |

**PR 08 · Prove two projects work together.** Use the two pilot fixtures together on a test host. Record a day of local requests before enabling sharing in the real TypeScript project. Inventory the actual runner and package scripts with its owner. Do not assume a particular JS framework. Make equivalent subscribers join a single live attempt. Initially disable reuse of completed test passes. Only combine nonidentical selections when independence and result attribution have been demonstrated.

A 16-core example reserves four cores for the desktop. A Rust grant of four leaves eight for TypeScript. Four independent suites could use two workers each if memory permits. Six identical-cost requests with two duplicates consume 32 instead of 48 CPU-minutes at eight CPU-minutes per suite. This is a test scenario. Replacing two duplicate runs is the source of the saving. Limiting concurrency alone earns no assumed CPU reduction.

**Exit test.** Verify subscriber cancellation, concurrent repositories, unchanged and changed lockfiles, different seeds, stale generated files, isolated fixtures, unsupported runner limits, memory pressure and daemon restart. Independently repeat a sample of shared results. Any unexplained discrepancy disables sharing for that profile while standalone checks continue.

## Stage 5 · Review the running app

**PR 09 · A separate preview.** Publish a local preview manifest for the last passing candidate. Include artifact digest, source revision, included changes, tested platforms, pending checks and expiry. Launch only on explicit request, with disposable app state and isolated test services. Never connect a preview to live terminals or production data by default. Give it a visible candidate label. Keep the last usable preview available during a failed build and show how far behind it is.

**PR 10 · Compare a behaviour.** Let the reviewer pick one feature to omit. Compute its dependent closure, display every affected change, and build the comparison on demand from the same base. If removal cannot produce a valid tree, show the dependency instead of inventing a comparison. Record the decision against the scenario, expected result, evidence and reviewed heads. Keep the whole PR diff available. Reopen an affected decision when its evidence changes. Never carry code approval across a changed head implicitly.

Use a synthetic disconnect during recording as the first scenario. Demonstrate a single file with a marked gap versus two independent clips. Bound any competing implementation by an approved time and compute allowance. Keep both options until the owner chooses. Capture a reproducer only with consent.

**Exit test.** Reject mismatched digests, unsupported platforms and expired previews. Verify that withdrawing one change includes its dependents, closing a preview leaves the normal app and terminals alone, and a new head invalidates the affected decision. In the trial, a preview costing 12 minutes needs to prevent one 24-minute review round per two tasks to break even.

## Stage 6 · Coordinate before changes collide

**PR 11 · Live compatibility radar.** Begin with declared API or schema changes and active consumers from the enrolled repository. Add Rust and TypeScript symbol information where available. File overlap is a private hint. A failing contract example on a pinned combination is actionable evidence. Send each affected author the interface, call site, reproducer and compatible checkpoint. Deduplicate by producer revision, consumer revision and scenario. Clear resolved warnings and expire offline claims. Measure confirmed warnings, unnecessary interruptions and time to repair.

**PR 12 · Convert duplicate work.** Compare declared outcomes, acceptance examples and changed areas before proposing a role split. Exclude planned alternatives, shared ancestors and noisy registry files. Show the current owners and actual overlap. Default to a suggestion. With explicit project permission for automatic reassignment, one agent keeps implementing and another tests edge cases or platform parity at its next safe turn boundary. Record both roles, notify both chats and support restoring the assignments. Preserve branches, conversations and edits. A model’s similarity estimate cannot close a PR or discard work.

**Exit test.** Fixtures cover genuinely duplicated work, deliberately competing designs, shared files with different intentions, stale signals, a missing consumer and an offline host. Verify that unrelated chats receive nothing. Start with suggestions only and review false matches before enabling automatic reassignment.

## Stage 7 · Make review findings executable

**PR 13 · Link a finding to a regression test.** For a confirmed issue, capture a minimal synthetic example. Demonstrate the intended failure on the earlier revision and a pass on the fixed revision. Keep the reviewed test in the project. Store the stable test name, profile, related symbols, finding reference and last verified revision in queue metadata. Leave private transcripts and raw logs out of the mapping.

On a relevant change, run that test early even when the edited module differs. Record its unique catches and CPU cost. A renamed or missing test is missing coverage. A flaky test needs investigation and must never silently remove a required gate. Remove a low-value early trigger independently of the test itself.

**Exit test.** A change in a different package triggers the recording regression. Verify correct routing for renames, deleted tests, zero matches, flaky results and a previously fixed scenario that fails again. Compare lead time against the normal suite.

## Stage 8 · Optimise batches and recover the rest

**PR 14 · Schedule by measured throughput.** Begin with the oldest ready offer and combine compatible waiting work without an intentional delay. In observation mode compare that policy with the original 50% group-pass threshold and a policy maximising expected independently landable features per CPU-minute. Include queue age, dependencies, platform costs, correlated failures, retries and the capacity needed to recover. Never let a score waive a test. Explain the chosen group and rejected members in the board and CLI.

At a hypothetical independent 90% pass rate, groups of six and ten yield 3.19 and 3.49 first-pass merges. A cost increase above 9.35% erases the larger group’s advantage. Use measured joint outcomes before changing the default. If there is too little evidence, keep immediate grouping and a hard cap.

**PR 15 · Race the repair.** On a reproducible failure, send the original agent the diagnostic and scenario. Use one spare slot to check the candidate minus the suspected change and its dependents while the author works. If attribution is ambiguous, probe smaller combinations against the same base and stop at the configured budget. Two passing halves do not prove which pair is responsible. Report a joint failure only after reproducing it. Keep unsolved cases in the inbox.

A passing subset earns its own result. Recheck the exact winning candidate against all required gates. The first successful promotion invalidates competing candidates based on the previous tip. Cancel unnecessary probes, never unrelated work. Start with two probes per failed group and log any reason to exceed it for a future policy review.

**Exit test.** Exercise single faults, multiple independent faults, pair-only failures, a broken base, an infrastructure failure, a delayed repair and a changed dependency. With no spare slot, use the normal repair path. Measure unrelated PRs unblocked per extra CPU-minute and actual publication delay.

## Protected landing and delivery

### PR 16 · Prove the GitHub contract in isolation

Use a disposable repository with equivalent rules and synthetic PRs before changing any production workflow. Record the actual API outcomes and tested policy versions. Require these demonstrations.

| Experiment | Required evidence | If it fails |
| --- | --- | --- |
| Draft PR, one merge commit per feature, fast-forward to its base | Each PR retains its review history and reports merged on the intended base | Keep today’s review and merge path. Test explicit readiness with duplicate CI prevention separately |
| Required checks, app identity and protected refs | A status from the wrong issuer cannot authorize a push. A correct candidate can advance without bypass | Remain advisory. Keep credentials inaccessible to agents and checked code |
| Stale head, changed base or missing required job | Advancing the old candidate is refused even after an earlier pass | Stop promotion and reassemble. Never force-push |
| Train and publishing workflows | Matrix tests run on the train. No preview, train or fork can sign or publish. Existing release actor and exact-SHA checks still pass | Keep existing CI and release workflows enabled |
| Partial failure and restart | Ref advanced but local acknowledgement lost is reconciled once. An ambiguous result stops for review | Disable writes until the remote tip and operation record agree |

The current [release workflow](../.github/workflows/release.yml) calls [check-ci.py](../scripts/release/check-ci.py). It checks the exact revision, eligible event, trusted actors and required successful jobs on `main` or `release/<sha>`. A passing `train/main` alone is insufficient. Preserve the current main run. Removing duplicate work requires a separate reviewed change that proves equivalent evidence, including actor and branch restrictions.

### PR 17 · Enable promotion one boundary at a time

1. Post only advisory summaries from an isolated publisher after verifying the manifest and current heads. A worker that can execute project code must not hold publishing credentials or manufacture authoritative evidence. Use a trusted verifier that controls the required run and validates its outcome. Local user-writable records alone cannot authorize promotion.
2. Run a shadow train with no protected-ref writes. Construct one merge per reviewed PR. Rebuild after any fixer edit, base change, missing approval or changed workflow. Compare decisions and platform coverage with the current path.
3. Enable an owner-confirmed `dev` fast-forward for one trusted repository after full Linux checks. Before the write, verify expected old tip, exact candidate, membership, live review state and required app checks. If a required precondition cannot be enforced at the write boundary, keep manual landing. Record the operation before the attempt, then reconcile with the remote.
4. Enable `main` separately after the exact candidate passes the approved platform matrix and release-policy experiment. Preserve the existing publishing path and release controls. Expand automation only after a successful manual trial and explicit policy approval.
5. On platform failure, hold `main`. Reproduce the fault, identify dependent changes and prepare a reviewed revert on `dev`. Never rewrite shared history. Revalidate the repaired train. Keep later independent work moving where the base allows it.

### PR 18 · Close the loop with users

Map feature ID and approved behaviour to each included PR, verified commit, signed artifact, release channel and first confirmed availability. A skipped or superseded beta can be covered by a later build only if it still contains the feature. A revert invalidates the mapping. Require evidence for every requested platform. Report private preview, beta and stable availability separately. Unknown distribution status remains pending.

Instrument the exact time a failed gate becomes known. In the snapshot, platform jobs on 14 failed beta runs with a failed CI gate used about 4,918 runner-minutes. Only work still avoidable at decision time is recoverable. First simulate suppressing expensive packaging after a known failure. Preserve overlap while CI is pending. Keep signing, attestation and publishing gates intact. Validate against [release policy tests](../scripts/release/tests/test_check_ci.py) and [automatic beta tests](../scripts/release/tests/test_auto_beta.py).

**Exit test.** A feature spanning two platforms counts once, after both become available. A cancelled beta, missing artifact, rollback or cherry-picked fix cannot create a false delivery. Reconcile a failed distribution query after restart. Show a separate adoption metric only if actual usage evidence exists.

## Engineering contracts

### Ownership and interfaces

| Existing location | Change |
| --- | --- |
| `crates/sheprd-automate/src/daemon.rs`, `daemon/prs.rs` | Keep one scheduler per host. Drain bounded requests and worker completions on the existing tick. Reuse PR polling and backoff. Never run Git, builds or network waits on the tick |
| `crates/sheprd-automate/src/store.rs`, `store/` | Add queue tables and a forward migration using the next available schema version. Test fresh installs, upgrades, locking and refusal to open newer schemas |
| `crates/sheprd-automate/src/process.rs`, `runner.rs`, `rail_progress.rs` | Reuse process-tree sampling, timeout, stop handling, existing host caps and rail limits. Keep build capacity separate from agent counts. Sampled CPU is approximate, especially for short-lived children |
| `crates/sheprd-automation/src/report.rs` | Define shared, versioned queue reports once without the engine. Keep existing status readers compatible. Reject unsupported capabilities explicitly |
| `crates/sheprd-vcs/src/checkpoint.rs`, `git/` | Reuse host and checkout identity. Keep explicit integration inputs separate from automatic rollback snapshots |
| `crates/sheprd-traces/src/sync.rs`, `crates/sheprd-client` | Reuse authenticated host transport, bounded messages and replica sequencing. Negotiate extensions independently of session history |
| `crates/sheprd-gpui/src/automations/`, `orchestrator/` | Reuse host fetch workers, PR views and worktree rails. Display pending state on the next frame, steps for long work and recoverable errors in place |
| `crates/sheprd-gpui/src/worktree_scripts/`, `sheprd chat rail run` | Integrate approved setup and test entry points before process launch. Preserve existing script trust, output, target and exit semantics. External hooks require their own opt-in |

Start with private modules in these crates. Keep session ownership and UI rendering separate. No Herdr changes, new runtime or network service is required for the pilot. Use the [CLI contract](engineering-guide.md#command-line) for app actions and the existing [automation daemon](automations.md) for headless work.

### Records and invariants

| Record | Key and contents | Invariant |
| --- | --- | --- |
| Capacity grant | Host, profile, owner, generation, parent grant, process identity, budget and last heartbeat | One charge per managed process tree. An expired heartbeat alone never proves a process exited |
| Offer | Host, repository binding, feature, generation, base, head, dependencies, profile and request ID | One pending generation per feature. An updated offer cannot mutate a running manifest |
| Candidate | Hash of the canonical ordered inputs, policy version and environment, plus actual commit and tree IDs | A replay can explain exactly what ran. Conflicting members and exclusions are retained |
| Attempt | Candidate, scope, profile digest, slot lease generation, start, diagnostic, finish, outcome and resource samples | Only the current lease can finish an attempt. Unknown, stale, cancelled and timed-out outcomes never count as passed |
| Subscription | Request, attempt, host, worktree and chat identity | A subscriber may leave independently. Revalidate the destination before delivery |
| Event and decision | Origin, monotonic sequence, operation ID, object generation, decision and reason | Append transitions and update the current projection atomically. Duplicates have no effect |
| Delivery | Feature, required channels, included commit, artifact identity, availability and reversal | Deduplicate by feature and audience. Keep incomplete work visible |

Claim one lease transactionally before launching work. Record only short state changes under the database lock. On restart, fence old completions, mark interrupted attempts and check that any old child has actually exited before reusing its slot. If ownership is uncertain, quarantine the slot. Never kill a process by name. A crash during a ref change requires reading the remote before retrying.

**Proposed pilot bounds.** One combined candidate slot, six members per candidate, 64 pending features per host, one pending revision each, two diagnostic probes, 20 minutes per exploratory job, 30 days of metadata and a 1 GiB aggregate private log budget. Bound individual logs during execution and expose only a redacted tail to an authorised viewer. Track checkout and build cache storage separately. Set a host disk budget after measuring one warm build. Refuse new work before exhausting disk. Evict only idle queue-owned artifacts without active references. These starting bounds are adjustable, and release jobs keep their own timeouts.

### Proposed commands and surfaces

These commands describe future behaviour. Ship each command with its implementation, parser and output tests, help, [CLI documentation](cli.md) and [automation guide](automations.md). Use `sheprd-automate queue` for host operations. The app’s own controls also need the matching typed control request, handler, `--window` and `--json` support, and managed agent help. No command skips a required confirmation.

| First PR | Proposed suffix after `sheprd-automate queue` | Result |
| --- | --- | --- |
| 01 | `mode --repo PATH off` or `observe`, `offer --repo PATH --feature ID --base SHA --head SHA --profile NAME --request-id ID`, `status`, `show ID`, `withdraw ID`, `pause`, `resume` | Durable offer receipt, observed state and bounded history. Pausing stops new execution |
| 03 | `profile approve NAME --hash DIGEST`, `mode --repo PATH pilot`, `run --profile NAME`, `capacity`, `cancel REQUEST`, `check ID` | Managed local command or candidate check, visible grants, cancellation and refusal reasons |
| 04–05 | `pod create`, `pod join`, `pod leave` | Membership and subscription changes with explicit targets |
| 06–08 | `replay --since TIME --policy NAME`, `profile show NAME` | Comparable timelines and effective profile |
| 09–13 | `preview show ID`, `compare ID --without FEATURE`, `alerts`, `decide ID CHOICE`, `regressions FEATURE` | Preview evidence, decisions and linked tests. Launch and reassignment respect owner policy |
| 14–18 | `submit PR`, `train show ID`, `log`, `delivery FEATURE` | Explicit landing intent, exact gates, operation history and release status |

Make every report available as bounded, versioned JSON. Return stable opaque IDs, state, reason, timestamps and a continuation cursor where needed. Include an explicit scope of standalone, combined or landing. Preserve typed errors and sources internally. Never embed raw logs, private prompts or credentials in shared reports.

## Pilot, rollout and rollback

Keep rollout switches independent. One host can observe a repository while another runs an approved pilot. A pilot has no write access to remote refs. Enable advisory publishing, promotion to each branch and release tracking separately. On downgrade, pause intake and drain active leases before changing binaries. Preserve the database and private refs until the new version has reconciled them.

| Checkpoint | Proceed when | Fallback |
| --- | --- | --- |
| Local observation | One day of representative offers and baseline timing, including rejected and abandoned work | Disable collection. Leave normal testing unchanged |
| Ten-worktree TypeScript pilot | The working-day criteria pass on the actual host with no integration branch required | Return to observation. Preserve project locks and any running user services |
| One local pod | Three-PR fixture passes, then six real agents complete a day with correct routing, no source mutations and no stale passes | Pause speculative checks, keep the receipts, run standalone |
| Shared checks | A week of comparable work shows lower CPU per completed task without worse p90 feedback. Investigate any unexplained disagreement | Disable the specific profile or host. Keep isolated execution |
| Product review | Twenty matched pairs, randomly assigning one of each pair to previews, show a useful direction on prompt-to-usable-build time and reviewer effort | Restrict previews to costly decisions. A small pilot cannot establish safety |
| Protected train | Disposable-repo tests pass, shadow decisions reconcile, owner confirms the first promotion and the current release path still works | Disable writes before restoring normal PR triggers. Check every in-flight PR has a working CI path |
| Wider use | More delivered features per comparable week with no increase in reversions, regressions or total CPU per delivered feature | Revert the last policy change, preserve evidence and inspect the new bottleneck |

**Measure every Friday.** Count unique features available to the requested audience, separately by channel and task size. Track median and p90 prompt-to-availability, oldest unfinished work by stage, reviewer minutes, agent wait, CPU-hours per feature, runner-minutes and seven-day regressions. Show missing telemetry and incomplete follow-up explicitly. Reconcile reversions and count a recovered feature once. Never add overlapping PR-hours to human or CPU savings.

Use the [snapshot and definitions](queue-briefings/data/README.md) for historical context. The 151.1-minute median applies to 86 matched PRs. The 86.6-minute replay is a scenario, not a delivery forecast. The first product target is 20% lower median prompt-to-usable-build time. Also test p90 actionable Linux failure below ten minutes and agent build wait below 5%. Treat the 50% CPU reduction as a stretch goal. A faster queue that leaves a publication backlog has not met the delivery goal.

**Stop conditions.** Immediately disable affected automation on a false pass, leaked private data, unauthorized action, incorrect host routing or a write outside queue-owned storage. Preserve diagnostic metadata, revoke affected capabilities and reconcile outstanding operations. Never delete user worktrees, rewrite shared history or stop unrelated daemons. Resume only after a regression test reproduces the fault and the relevant exit test passes.
