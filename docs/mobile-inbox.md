# Mobile chat inbox

Choose **Home → Filter agents → Online Computers Only** to hide chats and
terminal agents on disconnected computers, including chats in inbox folders.
They return automatically when the computer reconnects. Each device remembers
this choice. Turn it off in the same menu or choose **Show All Agents**.

In Home on iOS or Android, open the filter menu and choose **Select chats**,
or use **Select** in a chat's long-press menu. Select visible respects the
current scope, unread filter and collapsed sections. The selection covers
chat rows only. Tap a chat waiting for an answer to open it directly.

- Under **More**, choose **Mute push notifications** or **Unmute push notifications**
  for the selected chats. Each action shows how many chats it will change.
  For one chat, open **Session** and toggle **Push notifications**, even
  when the chat is waiting for an answer.
  The setting applies to every paired device for the life of each chat.
  It silences completions, errors and questions. Unread markers, desktop
  alerts and Live Activities continue. On desktop, use the gear in the
  chat composer. The host needs updated chat and remote control programs.
  A new chat starts with alerts on unless launched with
  `sheprd chat new --no-push --prompt "Review the patch"`. CLI and MCP changes to
  running chats require confirmation on the desktop within one minute.
- **Snooze** a working or idle chat for a duration or until a local date
  and time. Check the displayed end time before confirming. Work continues.
- **Settle** puts a quiet chat aside indefinitely. The host checks for a
  running turn, background activities, drafts, queued prompts and questions.
  Neither action closes a terminal, changes a favorite or marks a reply read.
- Find **Snoozed** and **Settled** in the same menu. **Wake** and **Reopen**
  return chats to their usual Home positions. **Undo** reverses the last
  acknowledged folder change per chat if no newer edit or activity intervened.
- **Read** and **More** use the existing read, unread and favorite operations.
  Undo checks the phone's latest chat, reply and mark before reversing a
  read or favorite change. Android rechecks the selected reply after
  waiting for earlier read requests and reconnecting. Home's unread count
  and mark-all exclude deferred chats. An approval, question, error, sign-in request, new
  message or queued input brings a chat back early. Progress updates leave
  it alone. Routine completion pushes are suppressed while deferred.

Each computer acknowledges its own changes. Review failures by computer and
chat and retry only the failed changes. A lost response can mean the edit
already landed. Refresh before reselecting a changed chat. These actions
have no offline outbox. Phones keep their existing composer, queue and
post-send steering. No edit selects a tab on the computer.

## Usage limits

An interrupted Codex chat can offer two separate actions. They require a
typed usage-limit failure and a reset reported by the same app-server
connection for exhausted quota windows. The latest exhausted window wins.
An unknown deadline offers **Check usage**. A generic error, a percentage
in Settings or a different provider cannot authorize a continuation.

- **Snooze until reset** only hides the chat. Wake it at any time.
- **Resume at reset** asks for confirmation for this one chat and time.
  The computer can continue while the phone is offline. **Cancel resume**
  withdraws the request before it runs. If cancellation is unconfirmed,
  reconnect and check the chat. An already running turn uses normal Stop.
- A changed or missing deadline cancels the old request and wakes a
  reset-based snooze. Review the new time before opting in again. After
  a known deadline, **Resume now** is a manual action. A second limit
  after the continuation requires manual input.

Run an updated [Automations daemon](automations.md) on the same computer
and under the same user as the chat for scheduled recovery. Its regular
tick checks global pause and available host capacity. A released recovery
counts against the same limit as automation starts until the turn ends,
even across a daemon restart. The daemon releases a private
one-use ticket containing only a timestamp and random identifier. This
does not install a script, start a daemon, create another agent, or grant
permissions. The original live session alone can consume the release. It
checks that the chat is still idle, has no pending work or draft and is
within 15 minutes of reset. New input received on the computer or a replaced
session invalidates consent. Sending a mode, model or option change cancels
the request immediately. Wait for settings to finish before opting in again.
The session sends a visible instruction to continue from existing progress
once. It never replays the original request or attachments. A message still
only on an offline phone is invisible to the host.

## Compatibility and diagnostics

The chat owns its inbox for the life of that session. Restarting or replacing
it discards inbox state, undo and consent. Disconnecting a phone leaves the
live session intact. Older hosts and T3 threads without the capability retain
normal read and favorite actions. Older phones can still show deferred chats.

Chat protocol revision 18 adds optional inbox state and conditional edits.
The remote daemon requests inbox changes separately while retaining its
older transcript revision. Native v2 Home exposes optional `summary.inbox`.
Paired devices post `session`, `revision`, `action` and optional `until_ms`
to `/api/v2/chat/{pane}/inbox`. Times are Unix milliseconds. A stale request
fails on the host even if checked on the client first. The response contains
the current state. Do not retry a stale edit against a different session.

Use [`sheprd chat inbox`](cli.md) to inspect the live state or cancel a
pending resume. Scheduling is offered through the paired phone confirmation.
