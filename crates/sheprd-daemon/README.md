# `sheprd-daemon`

Shared library core for `sheprd-acp`'s native session daemon (`docs/sheprd-daemon-plan.md`).

Provides blocking-I/O primitives with no GPUI or Tokio dependency:

- `boot`: cross-platform OS boot identifier (`BootId`, `current_boot_id`).
- `paths`: private state directory layout (`state.db`, control socket/pipe, lock/info files, PTY holder endpoints, scrollback directories).
- `protocol`: Stream 0 length-prefixed JSON wire (`VERSION = 1`, `REVISION = 1`, 16 MiB frame bound) and `multiplex` v3 `StreamKind`.
- `holder_protocol`: length-prefixed binary/JSON framing between `sheprd-acp daemon` and detached `sheprd-acp pty-holder` processes.
- `store`: SQLite WAL persistence (`meta`, `terminals`, `chats`, bounded `command_receipts`) and boot revival / auto-resume loop-breaker queries.
- `scrollback`: bounded rotating disk ring-log (`RingLog`, 2 x 4 MiB) and terminal replay sanitizer (`sanitize_replay`).
