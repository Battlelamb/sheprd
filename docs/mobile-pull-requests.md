# Pull requests on mobile

Open an existing pull request from GitHub, a workspace, Changes or the
agent activity panel. Workspace links must identify the same repository and
number as the workspace badge. Older computers can supply just a canonical
HTTPS pull URL and number. Unsupported links keep the browser fallback.

## Review a hosted revision

1. Check the account, repository and revision. For a fork, actions target
   the base repository. The phone never pushes to the fork.
2. Open **Files changed**, choose a text patch and tap an added, removed or
   context line. Save a pending comment. Tap the same line to edit it.
   **Mark viewed** updates the account's personal GitHub state after confirmation.
3. **Submit review** lists the pending comments. Choose Comment, Approve
   or Request changes. Write a summary for Comment or Request changes.
   Check the preview before publishing. Authors can only comment on their own PR.
4. **Review threads** shows published conversations. Reply, resolve or reopen
   separately. Each action has its own confirmation. An outdated thread stays
   on its original anchor. Opening the file shows the *current* patch.

## Resume a review

With the phone's own sign-in, **Save pending comment** and the summary
field save a local draft. Reopen the PR with that account to resume.
**Hide viewed files** hides only VIEWED entries. Dismissed views reappear
as **Changed since viewed**. Unsaved line editor text, replies and metadata
edits stay temporary. Feedback written with a computer lease stays in
memory until the phone signs in as the same reviewer. Before saving, the
app combines the phone draft and any session edits. If two different
comments share a line, choose a new line for the saved comment.

Offline, reopen the PR to see its last saved comparison and age. Android
downloads patches on opening Files changed. iOS reads them with PR detail.
Missing, binary and oversized patches can have no selectable lines.
Refresh online before acting. Nothing publishes or marks files automatically.

When either revision, ref or source repository changes, old comments stay
in **Submit review** with their original location and text. Use **Choose a
new line**, inspect the current file and confirm the replacement anchor.
An occupied line cannot be overwritten. Cancel to keep the original or
remove the obsolete comment. A changed comparison resets the decision to
Comment. Select the decision again and check the preview. Finish existing
GitHub pending reviews there. Workspace **Review Changes** and private agent
feedback stay separate.

Each phone keeps up to eight snapshots of at most 4 MiB each. Drafts have
a separate limit of 100 records of 512 KiB each. Snapshot eviction keeps
drafts. A save failure leaves the active review in memory. An unreadable
draft prevents editing until it can be restored. Unlock and refresh to
try again. iOS writes
atomically with complete file protection and backup exclusion. Android
uses authenticated AES-GCM encryption with an Android Keystore key in
no-backup storage. Signing out clears the local archive and fences stale
saves. Remove notes and empty the summary to discard a local draft.
An accepted review clears that draft. An uncertain response requires a
manual GitHub check and refresh. No credential or queued command is saved
in the archive.

## Git publication and workspaces

Both detail screens accept the GitPullHandoff carried by the PR summary. It retains the GitHub
server, base and head repositories, refs and commit IDs, number, canonical
HTTPS URL, local working branch and publishing login. A different account
or comparison blocks writes from this receipt. Open the latest PR from
GitHub to review it separately. Existing links work without a receipt.

On Android open a matching workspace, or choose **Work on PR** to confirm
a new terminal worktree on a computer with the base repository. The app
checks the computer's source listing and rereads the hosted revision
before using the existing pull source. An older computer that cannot
confirm the source cannot create this checkout. The host fetches the PR
ref at execution time, so inspect the checkout after a concurrent push.
This shortcut sends no prompt. iOS uses Checked out on.

## Failed checks and management

Under **Checks**, open a failed Actions job to read a bounded excerpt. Edit
the private prompt, choose a chat in a matching workspace and confirm the
send. Inspect the text before sharing it with an agent. Logs may contain
sensitive data. With no matching chat the excerpt is still readable.
**Rerun failed jobs** applies to the named Actions run, including dependencies,
and may use CI minutes. Refresh for the result. External checks keep their link.

**Manage pull request** edits the title and description, requests or removes
reviewers by login or `/team-slug`, converts between draft and ready, and
closes or reopens a PR. Merge offers the repository's allowed methods. A
blocked, queued, conflicting, behind, unknown or draft PR must first become
eligible. Finish pending review feedback before merging. Optional failing checks show a warning.

## Data and recovery

- The native clients use the existing phone sign-in or a computer's GitHub
  lease. The host's optional CLI reads, checks and log fallback remain separate
  from consent to share a sign-in. There is no new daemon endpoint, token
  store, offline write queue or automatic permission escalation.
- The GitHub client owns the target (host, owner, repository and number),
  viewer, head, capabilities and typed actions. Workspace identity is used
  for navigation and chat selection. A later merge request provider can
  supply its own target and supported actions at the detail route. Keep its
  credentials, capabilities and mutation rules separate from GitHub's.
- A fresh read precedes management writes. A changed account, revision,
  action-specific permission or conflicting metadata stops submission.
  Merge additionally sends `expectedHeadOid`. A review sends `commit_id`.
  Other writes have a small race window after preflight. GitHub enforces its
  repository rules and can refuse a token even when the account has access.
- A failed refresh can leave a last known snapshot. Reconnect and refresh
  before writing. If an answer is lost, inspect GitHub before retrying.
  A private send is separate. Check the chosen chat before sending it again.
- The tools read up to 100 file states, 40 threads, 20 comments per thread,
  50 reviewer requests and 80 checks. A review holds up to 50 inline notes.
  Large or binary patches can lack line anchors. Open GitHub for remaining
  content, expired logs, missing permissions or unsupported enterprise fields.

## Verification

Use the shared synthetic `hosted_review.json` fixture and fake transports in
`HostedReviewTests` in both clients. Run `just ios-test` and, from `android/`,
`./gradlew :core-github:test :app:compileDirectDebugKotlin`. Inspect both
Design Catalogs under Surfaces. Check large text, dark mode, spoken labels,
rotation, offline refresh, ambiguous delivery, and a push during confirmation.
Keep real GitHub writes out of tests.
