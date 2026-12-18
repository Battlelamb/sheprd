# One-time chat dependencies

Use the existing `sheprd-automate` scheduler on a Unix host to run approved
[chat automations](automations.md#one-workspace-or-conversation) in dependency
order. For example, ask two chats to inspect different parts of a change and
have a third summarize their answers.

## Prepare the chats

Keep each target chat open and idle. In the mobile Automations editor, create
a **Manual** automation in a registered repository, choose a checkout and
**Continue** with the specific native chat. Save and review its plan on the
computer. Repeat for each chat. Each script needs exactly one manual trigger
with one checked `chat_task` step, a host-issued chat fingerprint, and no PR
watch or item input. Approve each exact script revision before using it.
Use plain text prompts. Graph runs prefix them with a unique task ID.

Save a file such as `review.json` beside the scripts in
`.herdr/automations/`. Script paths resolve relative to the JSON file.
The order of declarations does not matter.

```json
{
  "id": "review-42",
  "tasks": [
    {"name": "api", "script": "inspect-api.luau"},
    {"name": "tests", "script": "inspect-tests.luau"},
    {"name": "summary", "script": "summarize.luau", "after": ["api", "tests"]}
  ]
}
```

From that directory, use your own terminal on the host.

```sh
sheprd-automate graph check review.json
sheprd-automate graph submit review.json
sheprd-automate graph show review-42 --json
```

Check prints the prompts, destinations, hashes and edges without running
them. Submit asks you to type the graph ID after reviewing these routes.
It can spend tokens and send information across repositories and providers.
Only approve routes where it is safe to share the agents' answers. Each
direct dependency contributes its last agent text entry, up to 4096 UTF-8
bytes, as a JSON pair of task name and text. A turn with no text supplies
an empty string. The scheduler labels answers as untrusted data and excludes
tool events, reasoning entries, patches and attachments. Text may itself
contain secrets or misleading instructions. The answers are stored in local
SQLite until their consumers finish or are cancelled, and become part of
the receiving chats' history.

Graph IDs are single use on a host, including after cancellation. IDs and
task names allow 1–48 ASCII letters, digits, underscores or hyphens. Use up to
16 tasks per graph, four direct dependencies per task, 64 KiB per manifest
and 64 unfinished tasks on the host. Duplicate names or edges, unknown names
and cycles are errors.

## Inspect or stop

Run `sheprd-automate graph show review-42` to see each dependency and run ID.
Use `sheprd-automate runs show RUN` for details. Replace RUN with that number.

- Pending tasks wait for every prerequisite. Ready tasks wait for the
  scheduler, loaded script revision, host slots and token caps. The scheduler
  starts at most one graph task per tick. Independent tasks can overlap.
  A pause, disable or different approval holds dispatch. Only the original
  approved script hash can run. A changed or busy destination can fail at
  delivery. The scheduler never selects another chat.
- Running includes time waiting for normal chat approval or a question.
  Answer in the original chat before the step timeout. Only a matching
  prompt, acknowledgement, successful turn summary and completed automation
  run release dependents. Failed, stopped or interrupted tasks block their
  descendants. An interrupted delivery may still have taken effect. Inspect
  the chat before creating any replacement graph. Unclaimed work survives
  restart and claimed tasks are never automatically replayed.
- `sheprd-automate graph cancel review-42` cancels pending and ready tasks.
  Use `sheprd-automate stop RUN` to stop an active worker. Stopping the wait
  does not retract a delivered prompt or stop the chat itself.

Update the scheduler and CLI together. This feature upgrades the automation
database to schema 5. Older schedulers cannot open that schema. Native chat
socket delivery is unavailable on Windows.
