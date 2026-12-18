# Durable ACP turns

A native built-in chat with a kept thread saves its active prompt and waiting
queue on the agent's computer. Restore that same thread, for example with
`sheprd-acp --resume SESSION --thread THREAD codex`. A new thread, a custom
ACP command without a kept thread, and a T3 Code stream have separate lifetimes.

After a restart, **all recovered prompts wait for review**. The interrupted
prompt comes first, followed by the saved queue in order. A prompt may already
have changed files or reached an external service, even if the transcript
has no reply. Check the conversation, files and any external effects before
choosing **Send Now**. Remove work already done. Editing a held prompt leaves
it held. Stop holds the waiting queue and requests cancellation of the active
turn. A confirmed cancellation ends that turn. Losing the connection before
confirmation leaves the turn for review.

Files remain references to absolute paths. Check their contents before sending.
The journal saves filenames and paths with the prompt and its origin. It does
not copy file bytes. A missing file blocks sending, and a missing queued file
holds the queue. Edit the attachment list or withdraw the prompt. An existing
file may have changed since acceptance. A new dispatch uses the existing ACP
file preparation and size limits.

## Inspect saved turns

Run `sheprd-acp turns THREAD` on the host that owns the thread. The command
reads one committed snapshot and prints JSON. It never sends a prompt.
`stored` indicates whether a journal exists. `turns` lists the active command
first, then waiting commands, with each command ID, attachment count, saved
hold flag and `dispatch_uncertain` flag for outstanding dispatch or steering.
These are saved flags. A restarted chat additionally holds every row in memory.
An empty array can coexist with saved receipts. The report omits text, paths,
edit tokens and device information. Invalid storage causes a nonzero exit.

## Integration

- `session::ConversationBackend::submit` accepts a connection, command ID and
  existing protocol command. Wait for the correlated Ack. Native sessions
  commit before acknowledging accepted prompts or queue changes. The T3 adapter
  uses its bounded worker and waits for T3's verdict. T3 remains authoritative.
- The native session serializes all changes. Check admission policies before
  `begin_dispatch` and steering. Use `publish_queue` for a command mutation,
  `update_queue` for internal changes and `hold_queue` to pause. A dispatch
  atomically moves the row to active before the RPC. Steering saves its marker
  before exposing the prompt to a hook or harness. The matching prompt response
  retires the active row at the existing turn summary boundary.
- `session/durable/store.rs` defines the private `TurnStore` contract. A backend
  must replace the whole snapshot atomically under the thread lock. Offline
  operations such as rewind should hold that lock and check
  `session::durable::pending(dir, id)?`. File existence alone includes receipts.
  A fork with a new thread ID starts without the source queue.
- The versioned file is `THREAD.turns` beside the thread record. It contains
  plaintext in the private thread directory. Writes sync a private temporary
  file, replace the destination and sync the directory on Unix. The file is
  capped at 4 MiB including JSON escaping. The queue allows 32 waiting prompts
  and 1 MiB of waiting text plus one active prompt. Recovery may show 33 rows.
  Invalid files, failed writes and a lost thread lock pause dispatch.
- Reuse the same command ID for a retry. Outstanding prompt IDs are pinned.
  The most recent 256 accepted turn command IDs survive restart, including
  edits, withdrawal, Send Now and Stop. Terminal responses and withdrawals
  discard the corresponding prompt payload from the journal. Rejected commands
  and unrelated settings use the live session cache. Older IDs may expire.
  The journal cannot prove exactly-once execution at an external provider.

Run `cargo test --locked -p sheprd-acp --bin sheprd-acp session::tests::kept::durable`
for restart and storage regression tests using temporary threads and a fake agent.
