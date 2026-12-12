# Context in a mobile chat

In a writable agent chat, use **+ → Files**, **Chat**, **Pull request** or **Terminal output**. A supported paired computer is required. Adding context never sends a message. Tap an item to inspect, reopen, replace or remove it. **Preview message** shows the exact text and attached pictures. Return to the composer to send. A busy agent uses the normal queue.

- Type `@` at a word boundary to find paths in this worktree and other chat titles on this computer. Type `#` for PRs in the workspace's GitHub repository. Suggestions include recent open PRs (up to 50), a linked PR where available and direct number lookup. They require GitHub access. Choose a result to continue, then confirm the attachment. Only that query is consumed. Cancel keeps it. Use **+** for names containing spaces.
- [Files](mobile-worktree-files.md) can search by name or content, including unchanged files. Open a file, then use **Add path** or select the first and last lines and use **Add lines to draft**. A path includes no contents. A quote includes only the selected lines with the relative path and branch. The separate **Ask agent** action still sends its own question.
- Chat and PR references send identifying text. The agent receives neither a transcript nor a patch. A chat reference does not grant access to another session.
- Terminal output is a frozen copy of the selected pane's visible screen. Select rows by tapping two endpoints or entering numbers. The snapshot does not resize, scroll or type into the terminal. Check the selected text for secrets. Reopening captures a new screen for explicit replacement. A closed terminal does not invalidate an existing quote.
- The tray belongs to this phone and chat, in memory for the current app process. Leaving and returning keeps it. Ordinary draft text, including a typed search token, retains its existing sync behavior. Context records do not enter text draft sync, the clipboard, the file editor's recovery store or the Library. Restarting the app can lose unsent context. Forgetting the computer removes its context.

## Changes and failures

Messages with context require a live connection. Send or remove earlier messages in this chat’s [phone outbox](mobile-outbox.md) first. If the phone cannot read its outbox, recover it before trying again. Your draft and selections stay in the composer.

Before sending, the phone checks the attached file revisions, chat epochs, PR heads and destination. A file revision covers the exact document, including any changes outside the selected range. A stale quote stays visible alongside current lines where available. Reopen the file and select again, or remove the item. If the checkout moved, remove the old item and start from Files again. Review a new PR head before replacing it. Reselect a changed chat. If the computer is offline or an older version cannot verify the chat, reconnect or update it. Nothing is automatically retried. After a lost acknowledgement check the conversation before sending again.

When asking about selected lines or sending a private CI log to an existing chat, the phone captures the computer fingerprint, workspace, pane and optional `summary.epoch` from the selected row. A missing epoch requires reconnecting or updating the computer and selecting the chat again. The phone checks for earlier outbox messages before preparing a send and again after validating the destination. The host enforces the original epoch through dispatch.

File and GitHub checks are point-in-time reads. The prompt contains the frozen selection even if the host changes after validation or while queued. The destination epoch is checked again when the host dispatches the prompt.

## Integration contract

The local `DraftContext` v1 record belongs to a destination `PaneKey` and carries `id`, `version`, `device`, `workspace` (the source workspace), `destinationEpoch`, `kind`, `origin` and `label`. Display strings are never lookup keys. The following optional fields apply by kind.

| Kind | Fields |
| --- | --- |
| `file` | `branch`, opaque `checkout`, relative `path`, opaque `revision`, optional `first`, `last` and `text` |
| `chat` | `pane` and source `epoch` |
| `pr` | canonical HTTPS `url`, `number` and head OID in `revision` |
| `terminal` | `tab`, `pane`, `capturedAt` in Unix milliseconds, `first`, `last` and `text` |

Ranges are one-based and inclusive. Each selection allows 100 rows and 8 KiB of UTF-8. The draft allows eight records and 32 KiB of excerpt data. The rendered message including labels and quote prefixes must fit 256 KiB. Text, images and context remain separate until explicit submission. The preview and send path share the same formatter. Review owns diff anchors and annotations. Queue owns durable delivery, edits, retries and question attachments. The queue receives an ordinary prompt, so no new ACP records, uploaded source files or queue schema are required.

The authenticated `POST /api/v2/workspaces/{workspace}/context` accepts at most 4096 bytes. A `{"kind":"chat","pane":"p1"}` request returns only `epoch` for a connected chat in that workspace. A `{"kind":"terminal","pane":"p2","tab":"t2"}` request returns plain `rows` after checking the workspace, tab and daemon boot around the read. No hidden runs or terminal escapes are included. Screens over 128 KiB or 500 lines are refused. Files retain their existing confined endpoint. Context submissions use the existing `POST /api/chat/{pane}/command` with optional `context_epoch`. Other clients omit it and keep their existing behavior.

## Synthetic QA

On both platforms, open the Controls catalog and check the tray with large fonts and VoiceOver or TalkBack. In a synthetic paired workspace, try an unchanged file, an emoji before a middle-of-draft mention, marked keyboard input, a picture and a three-line terminal selection. Compare preview against the prompt. Change the source, expire the session, switch to a second computer with the same pane name and disconnect during validation. Verify that no stale submission succeeds, that Back and Remove keep the text and that the old host still supports ordinary messages.
