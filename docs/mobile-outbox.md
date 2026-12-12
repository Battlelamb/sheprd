# Sending from a phone without a connection

In a writable chat with a known session, use Send as usual. **On this phone**
holds messages in order for this pairing and pane. Open the group to edit or
remove one without disturbing the current draft. A picture belongs to its
message. If copying or storing a picture fails, the draft stays put. The
computer's own queued messages continue to offer **Steer now**, or **Send
now** for a held message.

If the same chat stays open in the foreground through a brief interruption,
one new typed text prompt can resume automatically. A five-second countdown
offers **Hold**. The interruption must still be under 30 seconds at dispatch.
The chat must be idle, unchanged, with no pending questions, sign-in, queued
turns or auto-accept. The session checks the exact cursor again. Pictures,
batches, edits, retries and restored messages require review. This applies to
new user prompts only. The app does not interpret natural language as a
safety policy. Use Hold or Remove for an instruction you no longer want run.

For review, inspect the computer, agent and model, then send the waiting
batch. A changed epoch (chat restart or replacement) cannot be overridden.
A new model, agent or auto-accept setting is shown before sending. Resolve
sign-in or permission requests in the live chat. The outbox never stores
answers, settings changes, terminal input, slash commands or action buttons.

Check the computer's detail screen for local copies if the original chat
is unavailable. Forgetting a computer or receiving revocation removes its
messages. Re-pairing does not retarget the old copies.

## Recovery

- A refusal permits Retry. A lost reply leaves the head locked. **Check
  delivery** reads the receipt without dispatching. Later messages wait.
- If the outcome stays unknown, compare the chat before forgetting the
  local copy or preparing another copy. The original might still run.
- New dispatches stop while backgrounded. On restart saved items require
  review. An interrupted write remains uncertain, including across a crash.
- Outbox storage is private to this installation, encrypted with AES-GCM
  using a Keychain or Android Keystore key, outside backup and shared draft
  storage. Text already shared by the online composer may be visible on
  another client. Outbox edits are never shared as drafts.
- Limits are 10 messages per chat, 50 total, 256 KiB of UTF-8 per message,
  four pictures up to 3,500,000 bytes each and 32 MiB of payload in total.
  After 24 hours messages are marked stale. After seven days they are
  excluded and cleared on the next outbox load or mutation.

## Protocol

A transcript advertising `prompt_delivery_v1` accepts guarded prompts.
Older computers and unsupported sessions retain normal live commands.
Offline messages never fall back to an unguarded command.

Authenticated `POST /api/chat/{pane}/deliveries/{id}` takes a client UUID,
a `target` (epoch, agent, model, auto_accept and optional seq), an optional
`draft_editor` and an ordinary `prompt` command including opaque uploaded
picture IDs. `GET` at the same path queries the receipt. The daemon reserves
the UUID under the authenticated pairing and pane before forwarding.
The body digest and one ACP command ID are bound to that reservation.
The session checks the target at command processing time. Only a matching
draft editor and exact text allow a shared draft to be cleared on acceptance.

The result is `accepted` with the command ID, `rejected` with a reason,
`gone`, `unsupported`, `full`, `conflict` or `unknown`. Acceptance means
the chat took the prompt, including into its queue. It does not guarantee
completion. A changed payload under a reserved UUID conflicts. A confirmed
refusal or an explicit replacement starts a new attempt. An interrupted
reservation stays unknown. The daemon retains up to 4,096 receipts for eight
days and refuses new reservations at capacity. The receipt file contains
digests, IDs, times and outcomes, never prompt text or picture data.
