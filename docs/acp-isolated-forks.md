# Fork a chat into a Git worktree

On iOS or Android, hold a completed answer and choose **Fork from this response**.
Pick an agent, review the visible text, and choose one of the following under
**Context**. Tap **Create worktree and chat** to confirm.

- **New worktree · After this turn** requires a unique saved checkpoint for
  that prompt and its adjacent baseline on this branch. It includes files
  captured by the checkpoint, including eligible files new at that point.
  Missing, expired or ambiguous links stop creation.
- **New worktree · Current tracked files** samples the checkout when you
  create the fork. This can include edits after the selected response.
  Files tracked in the index take their working contents. Untracked files
  stay behind. Pause other editors first if you need a consistent snapshot.

Both choices create a fresh branch named `chat-fork-<uuid>` under the host's
usual worktree root. The branch starts at the checkpoint's parent commit or
the current HEAD. Differences appear as unstaged edits and new files. The
original branch, files, staging area, drafts and pending work stay in place.
The child receives the [reviewed excerpt](rich-chat.md#fork-from-this-response-on-a-phone)
on its first ordinary prompt. It has its own thread with a link to the selected
response. No native provider history, tools or approvals are replayed.

## Availability and limits

The paired macOS or Linux host needs an active Herdr 2 core and a saved
thread at the root of a local Git checkout on a branch. The desktop must
have captured a linked turn to use **After this turn**. There is no automatic
fallback to current or shared files. Older hosts retain the shared choices.

Git worktrees share repository history, objects and configuration. This
isolates edits, not permissions. Use trusted repositories only. Sheprd
rejects symlinks, submodules, known credential paths, ignored entries and
suspected secrets in changed Git objects using the chat move checks. The
checks are heuristic and do not audit existing commit history. Review the
text and files before sharing with a provider. The checkout limit is
100,000 files and 2 GB, with separate limits on changed objects.

## Paired API

The existing authenticated `POST /api/v2/continuations` response preview
advertises `worktrees: true` when eligible. The preview ticket binds the
device, workspace, checkout, parent thread and reviewed text. Send `open`
with that ticket, the chosen agent, and mode `worktree_turn` or
`worktree_current`. The host resolves the prompt from the saved transcript.
The client supplies no path, ref or commit. Poll `status` with the same
ticket after a disconnect. Check for a new branch and workspace before
retrying an uncertain launch. A checkout created before a later failure
is left intact for inspection.
