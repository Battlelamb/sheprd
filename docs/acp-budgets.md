# Task budgets in ACP

In a kept chat with a built-in agent, send a standalone command before
starting work. For example, send `/budget set turns=5 tokens=50000 seconds=600`
and then send the task. Limits are optional positive integers. The first
limit reached pauses new work. Budgets are off by default.

| Command | Effect |
| --- | --- |
| `/budget` | Show the root thread ID, limits, status, usage and delegated turn count. |
| `/budget set turns=10` | Replace all limits, keeping usage and any manual pause. Omitted limits are removed. |
| `/budget extend turns=15` | Raise an existing ceiling to **15 total**. Other limits stay in place. |
| `/budget pause` | Hold waiting prompts and block further dispatch. |
| `/budget resume` | Clear a manual pause. Spent limits still apply. |
| `/budget off` | Disable limits and metering for new work. Keep the previous totals. |

Use **Send Now** to release a held prompt after reviewing it. Extending or
resuming alone sends nothing. A new prompt refused while paused must be
submitted again. Stop, permission answers and queue removal remain available.
The active turn can finish. A prompt steered into it shares its accounting.

For a read-only snapshot on the host, run `sheprd-acp budget THREAD --json`
with the UUID from `/budget`. Omit `--json` for text. The JSON object has
`budget` (including `thread`, `limits`, manual `paused` and `usage`) and
`pause_reason`, which includes exhausted limits. A thread without a ledger
shows an off budget with no measured work. Only the root chat changes limits.

## What counts

- A task uses the kept thread ID across restarts and provider switches.
  Measurement starts with the first dispatch under a limit. Earlier turns
  and turns already running when you first set a budget are excluded.
- A local delegated chat inherits the root when its initial brief identifies
  the parent endpoint and the start time of one of its 64 latest metered turns.
  This association stays with the child thread and can propagate to its
  children. Older links can lose attribution. Other hosts, custom commands,
  independent forks, provider internal workers and launches without that link
  have no separate accounting.
  An agent may already include internal work in its own usage.
- Each dispatch reserves a turn before sending, including failed, cancelled
  and interrupted attempts. If local delivery is refused before the prompt
  can reach the agent, the reservation is returned. A crash before delivery
  can still consume a slot. Tokens come from the provider's turn summary.
  A positive reported total takes precedence. If the total is zero and a
  breakdown is usable, the estimate sums input, output and cached reads
  using automation token accounting. Reasoning can overlap output. Context occupancy is never added.
  Missing or all-zero usage is unknown and pauses a token cap. To continue,
  set limits excluding the unknown measure or turn budgets off.
- Seconds count summed turn durations, including waits and concurrent work.
  Token and time limits apply when results arrive, so active work can exceed
  them. A positive change in reported cumulative USD cost during a turn is
  shown as an estimate in millionths of a dollar. Other costs are unknown.
  There is no billing guarantee or money cap.
- Local automation host and script caps continue to apply independently.
  A graph's name and job keys do not identify a kept conversation. A bound
  prompt entering a budgeted chat is subject to that chat's limits.

The session stores private, atomically replaced records under
`budgets-v1` in the thread directory. They hold identifiers and counters,
without prompts, attachments or patches. A per-task lock serializes reservations
and updates for up to 64 concurrent turns. The ledger remembers the last
64 successful budget edits by command ID. Retrying one after a restart
leaves newer limits and pauses intact. Pending reservations are checked
on the next write or metered dispatch. A lost lease marks the turn interrupted
with unknown duration and tokens. A corrupt ledger blocks dispatch.
