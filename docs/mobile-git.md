# Git from Changes

On iOS open a workspace’s Changes row. On Android open Review Changes.
The Uncommitted scope shows the computer, worktree, branch, short HEAD and
tracking counts. The Branch scope keeps the existing comparison and checks.
A fresh status read does not fetch. Remote → Fetch updates the tracking refs.
Pull and Sync start with a fetch. Sync leaves any outgoing push for explicit review. Review the resulting ahead/behind counts, then
choose Fast-forward on a clean branch with incoming commits only. For
divergence, conflicts, or an ongoing Git operation, finish on the computer.

## Review and commit

Tap a filename in Staged for HEAD to index, or Unstaged for index to working
file. The same path can appear in both. Stage applies all remaining edits
to that file. Unstage leaves the working file intact. Bulk operations list
the affected paths for confirmation. Discard in an unstaged file restores
its index version. Deleting an untracked file is irreversible. There is no
bulk discard. Conflicts have their own read-only rows.

Review commit lists the actual staged set. Write the message or use the local
filename suggestion, then edit it. The commit uses a copy of the reviewed
index under Git’s index lock. A successful commit installs the hook-updated
index so formatting changes stay committed. If another writer bypasses the
lock, Sheprd keeps that writer’s index and asks you to inspect the outcome.
No automatic stage-all, push or retry occurs. Normal hooks and signing run
on the computer. Handle hardware-key and credential prompts there.
History pages contain up to 30 commits from the snapshot HEAD. Open a commit
for its full message, statistics and patch.

Interactive review can call `GitStatus.reviewAction` in SheprdRemoteCore or
org.sheprd.model with the exact path, side and displayed snapshot. Submit the
result through the workspace’s `WorkspaceGit.send`. An absent result disables
the action. Never reinterpret a historical or branch comparison as a working
file. Annotation state and sending feedback remain with review.

## GitHub.com publishing

The host owner opts in with `github_publish = true` under `[remote]` in
Sheprd’s configuration, or the standalone daemon’s `serve --github-publish`
option. This grants paired devices permission to push and create PRs with
the host’s active GitHub.com CLI sign-in. The existing `github_cli` and
`--github-cli` flags only enable reads. Demo mode has neither capability.
A changed service configuration takes effect when the daemon next runs with
those options. No sign-in or configuration change is performed by the phone.

Push targets the configured tracking branch. Publish creates the same-named
branch on origin, then sets tracking. These operations use GitHub.com HTTPS
with the reviewed account, including for recognized GitHub SSH remotes.
Mobile HTTPS fetch and push require certificate verification, refuse
redirects and reject matching Git `sslCAInfo` or `sslCAPath` overrides.
Use the computer for remotes requiring a custom certificate authority.
Different fetch and push URLs, multiple URLs and unsupported providers are
refused. A rejected or ambiguous remote write requires inspection. If the
remote succeeded but the local tracking update failed, fetch and repair
tracking on the computer. No force update is offered.

For a pull request, enter short published branch names. Blank base uses the
repository default. Blank head uses the destination branch. A fork uses
origin as head and upstream as base. Check branches first. Existing open PRs
for the exact pair are offered directly. Otherwise review the viewer, both
repositories, revisions, draft choice and editable text. Suggestions are
local templates. Creating never pushes. The returned `GitPullHandoff` carries
provider, server, baseRepository, headRepository, number, url, baseRef, headRef,
baseOid, headOid, workingBranch and account. The iOS `GitPullDestination`
and Android `GitPullHandoff.destination()` keep the entire receipt in the
PR summary’s `publication` field. Android restores it with the navigation
stack. Open by base repository and number. PR management owns subsequent
actions and revalidation against the current account and comparison.

## Wire and recovery

Paired requests use `POST /api/v2/workspaces/{workspace}/changes/git` with a
JSON `action`. A successful `status` reply with `status.version == 1` enables
this workflow. Unsupported hosts retain the original read-only GETs. The
`github` field describes publishing permission independently of read access.
No automatic fallback to a commit-all endpoint is allowed.

| Action | Additional request fields |
| --- | --- |
| status | None |
| diff | snapshot, paths (one), staged |
| history, detail | snapshot, offset for history or full reachable revision for detail |
| stage, unstage, discard | snapshot, id, paths (one for discard) |
| commit | snapshot, id, message (1–4096 bytes, nonblank) |
| fetch, fastForward | snapshot, id |
| preview | snapshot, purpose (push, publish or create), optional base and head for create |
| push, publish | snapshot, id, guard from preview |
| create | snapshot, id, guard, exact base and head, title, message (body), draft |
| receipt | id of the original write |

The daemon resolves only listed workspaces. A checkout claim serializes
writes with other cooperating processes. A snapshot covers device, workspace,
host boot, checkout, branch, HEAD, staged changes, affected file contents,
tracking refs, remotes and author. Snapshots expire after ten minutes.
Publishing repeats the viewer and ref query, checking account and repository
IDs, selected refs and revisions against the preview. GitHub creates by branch
name. A concurrent change after preflight can still race that mutation. A
mismatched reply is reported as uncertain, never retried.

The phone remembers the pending UUID per device and workspace. The host
reserves a private record before mutation and saves a result under
`mobile-git` in its state directory. It retains a request digest and outcome,
without patches, commit messages or credentials. At most 4096 active records
are accepted, with cleanup after 24 hours on subsequent writes. Check
operation reads the receipt only. A missing, interrupted or uncertain record
keeps writes blocked. Inspect history, files and the remote on the computer
before explicitly clearing the reminder. Offline writes are never queued.

This version requires an existing HEAD and a named branch. It bounds the
request to 128 KiB, the change set to 256 paths, working content to 32 MiB,
and patches to 512 KiB and 5000 lines. Large, non-UTF-8, symlink or submodule
changes may need desktop review. Checkout switching, conflict editing, rebase,
force push, GitLab and persistent review drafts are outside this workflow.
