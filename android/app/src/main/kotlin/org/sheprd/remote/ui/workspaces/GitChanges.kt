package org.sheprd.remote.ui.workspaces

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import org.sheprd.github.GitHubPullSummary
import org.sheprd.model.*
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.SheprdColors

internal fun LazyListScope.gitChanges(
    git: WorkspaceGit, label: String, computer: String, onOpenPull: (GitHubPullSummary) -> Unit,
) {
    val s = git.status
    item("git-identity") {
        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(Tokens.Space.xl)) {
                Text(label, style = MaterialTheme.typography.titleMedium)
                if (s != null) {
                    Text("$computer · ${s.worktree} · ${s.branch} · ${s.head.take(8)}")
                    Text(if (s.upstream.isEmpty()) "No upstream"
                        else "${s.remote}/${s.destination} · ↑${s.ahead} ↓${s.behind}")
                    if (s.blocked) Text("Operation or conflict in progress. Resolve on $computer and refresh.")
                    if (s.files.isEmpty()) Text("Working tree is clean")
                }
                if (git.stale) Text("Last known files · Refresh to enable Git actions.")
                if (git.busy) { LinearProgressIndicator(); Text(git.step) }
                if (git.notice.isNotEmpty()) Text(git.notice)
                git.pending?.let { id ->
                    if (!git.busy) {
                        Button({ git.send(GitRequest(GitAction.receipt, id = id)) }) { Text("Check operation · No retry") }
                        TextButton({ git.acknowledge = true }) { Text("I checked the outcome on the computer…") }
                    }
                }
                git.handoff?.let { p ->
                    TextButton({ onOpenPull(p.destination()) }) { Text("Open ${p.baseRepository} #${p.number}") }
                }
                TextButton(git::refresh, enabled = !git.busy) { Text("Refresh Git") }
            }
        }
    }
    if (s == null) return
    val conflicts = s.files.filter { it.conflict }
    if (conflicts.isNotEmpty()) gitGroup(git, s, conflicts, false, "Conflicts")
    if (s.staged.isNotEmpty()) gitGroup(git, s, s.staged, true, "Staged")
    if (s.unstaged.isNotEmpty()) gitGroup(git, s, s.unstaged, false, "Unstaged")
    item("git-actions") {
        Column {
            if (s.staged.isNotEmpty()) {
                Button({ git.page = GitAction.commit }, Modifier.fillMaxWidth(), enabled = !git.locked) {
                    Text("Review commit · ${s.staged.size} staged")
                }
            }
            if (s.github && (s.canPush || s.upstream.isEmpty())) {
                val publish = s.upstream.isEmpty()
                OutlinedButton({ git.showRemote(if (publish) GitAction.publish else GitAction.push) },
                    Modifier.fillMaxWidth(), enabled = !git.locked) {
                    Text(if (publish) "Publish branch…" else "Push ${s.ahead} commits…")
                }
            }
            if (s.github) {
                TextButton({ git.showRemote(GitAction.create) }, enabled = !git.locked) { Text("Open or create pull request…") }
            } else Text("GitHub publishing is off. The computer owner can enable github_publish under [remote] in the config file.", style = MaterialTheme.typography.bodySmall)
            Row {
                TextButton({
                    git.page = GitAction.history
                    git.commits = emptyList()
                    git.send(GitRequest(GitAction.history, s.snapshot))
                }, enabled = !git.busy) { Text("Commit history") }
                Box {
                    var show by remember { mutableStateOf(false) }
                    TextButton({ show = true }, enabled = !git.locked) { Text("Remote ▾") }
                    DropdownMenu(show, { show = false }) {
                        DropdownMenuItem({ Text("Fetch ${s.remote}") }, {
                            show = false
                            git.send(GitRequest(GitAction.fetch, s.snapshot))
                        })
                        DropdownMenuItem({ Text("Pull · Fetch and review first") }, {
                            show = false
                            git.send(GitRequest(GitAction.fetch, s.snapshot))
                        })
                        DropdownMenuItem({ Text("Sync · Fetch and choose next step") }, {
                            show = false
                            git.send(GitRequest(GitAction.fetch, s.snapshot))
                        })
                        DropdownMenuItem({ Text("Fast-forward to ${s.tip.take(8)}") }, {
                            show = false
                            git.send(GitRequest(GitAction.fastForward, s.snapshot))
                        }, enabled = s.canAdvance)
                    }
                }
            }
            if (s.behind > 0) Text(when {
                s.ahead > 0 -> "Diverged. Inspect history on the computer."
                s.canAdvance -> "Use Remote → Fast-forward to pull ${s.behind} commits."
                else -> "Finish local changes before pulling."
            })
        }
    }
}

private fun LazyListScope.gitGroup(git: WorkspaceGit, s: GitStatus, files: List<GitEntry>, index: Boolean, title: String) {
    item("git-$title") {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("$title · ${files.size}", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            if (!s.blocked) TextButton({
                git.confirm = GitRequest(if (index) GitAction.unstage else GitAction.stage, s.snapshot, paths = files.map { it.path })
            }, enabled = !git.locked) { Text(if (index) "Unstage all" else "Stage all") }
        }
    }
    items(files, key = { "$title/${it.path}" }) { f ->
        Card {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f).clickable(enabled = !git.busy) { git.showFile(f, index) }.padding(Tokens.Space.l)) {
                    Text(f.path.substringAfterLast('/'))
                    Text("${if (index) f.staged else f.unstaged} · ${f.path}", style = MaterialTheme.typography.bodySmall)
                }
                s.reviewAction(f.path, index, s.snapshot)?.let {
                    TextButton({ git.send(it) }, enabled = !git.locked) { Text(if (index) "Unstage" else "Stage") }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun GitSheets(git: WorkspaceGit) {
    if (git.acknowledge) {
        AlertDialog(onDismissRequest = { git.acknowledge = false }, title = { Text("Clear pending operation?") },
            text = { Text("Check the result on the computer first. This only clears the local reminder.") },
            confirmButton = { TextButton(git::clear) { Text("Clear locally") } },
            dismissButton = { TextButton({ git.acknowledge = false }) { Text("Cancel") } })
    }
    git.confirm?.let { r ->
        val destructive = r.action == GitAction.discard
        val delete = destructive && git.file?.unstaged == "?"
        val action = when {
            delete -> "Delete untracked file"
            destructive -> "Discard unstaged edits"
            r.action == GitAction.stage -> "Stage files"
            else -> "Unstage files"
        }
        AlertDialog(onDismissRequest = { git.confirm = null }, title = { Text("$action?") },
            text = {
                LazyColumn {
                    if (destructive) item { Text(if (delete) "Git has no copy. This cannot be undone."
                        else "Staged edits stay intact. Unstaged edits will be lost.") }
                    items(r.paths) { Text(it) }
                }
            },
            confirmButton = { TextButton({ git.confirm = null; git.send(r) }) {
                Text(action, color = if (destructive) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary)
            } }, dismissButton = { TextButton({ git.confirm = null }) { Text("Cancel") } })
    }
    val s = git.status ?: return
    val a = git.page ?: return
    ModalBottomSheet(onDismissRequest = { git.page = null }, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        LazyColumn(Modifier.fillMaxWidth().imePadding(), contentPadding = PaddingValues(Tokens.Space.xl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
            item {
                Text("${s.worktree} · ${s.branch} · ${s.head.take(8)}", style = MaterialTheme.typography.titleMedium)
                if (git.busy) { LinearProgressIndicator(); Text(git.step) }
                if (git.notice.isNotEmpty()) Text(git.notice)
            }
            when (a) {
                GitAction.commit -> {
                    item { Text("Commit as ${s.author} · ${s.unstaged.size} unstaged changes excluded") }
                    items(s.staged) { f ->
                        TextButton({ git.showFile(f, true) }, enabled = !git.busy) { Text(f.path) }
                    }
                    item {
                        Column {
                            OutlinedTextField(git.message, { git.message = it }, Modifier.fillMaxWidth(), label = { Text("Commit message") })
                            TextButton({ git.message = "Update " + s.staged.take(3).joinToString { it.path.substringAfterLast('/') } },
                                enabled = git.message.isEmpty()) { Text("Generate from staged filenames") }
                            Text("Local commit only. Hooks and signing run on the computer.")
                            Button({ git.send(GitRequest(a, s.snapshot, message = git.message)) },
                                enabled = !git.locked && git.message.isNotBlank() && git.message.toByteArray().size <= 4096) {
                                Text("Commit staged files")
                            }
                        }
                    }
                }
                GitAction.history -> {
                    items(git.commits) { item ->
                        ListItem(headlineContent = { Text(item.subject) },
                            supportingContent = { Text("${item.id.take(8)} · ${item.author} · ${item.date}") },
                            modifier = Modifier.clickable(enabled = !git.busy) {
                                git.patch = ""
                                git.page = GitAction.detail
                                git.send(GitRequest(GitAction.detail, s.snapshot, revision = item.id))
                            })
                    }
                    item {
                        Row {
                            if (git.offset > 0) TextButton({ git.send(GitRequest(a, s.snapshot, offset = git.offset - 30)) }) { Text("Newer") }
                            if (git.commits.size == 30) TextButton({ git.send(GitRequest(a, s.snapshot, offset = git.offset + 30)) }) { Text("Older") }
                        }
                    }
                }
                GitAction.detail, GitAction.diff -> {
                    if (a == GitAction.detail) item { TextButton({ git.page = GitAction.history }) { Text("Back to history") } }
                    else git.file?.let { f ->
                        item { Text("${if (git.staged) "Staged" else "Working tree"} · ${f.path}") }
                        val r = s.reviewAction(f.path, git.staged, s.snapshot)
                        if (r != null) item {
                            Row {
                                TextButton({ git.send(r) }, enabled = !git.locked) { Text(if (git.staged) "Unstage file" else "Stage file") }
                                if (!git.staged) TextButton({
                                    git.confirm = GitRequest(GitAction.discard, s.snapshot, paths = listOf(f.path))
                                }, enabled = !git.locked) { Text("Discard…", color = MaterialTheme.colorScheme.error) }
                            }
                        }
                    }
                    items(git.patch.lines()) { line ->
                        Text(line, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall,
                            color = when (line.firstOrNull()) {
                                '+' -> SheprdColors.PrReady
                                '-' -> SheprdColors.PrAttention
                                else -> MaterialTheme.colorScheme.onSurface
                            })
                    }
                }
                GitAction.create, GitAction.publish, GitAction.push -> item { GitPublishing(git, s, a) }
                else -> Unit
            }
        }
    }
}

@Composable
private fun GitPublishing(git: WorkspaceGit, s: GitStatus, action: GitAction) {
    val create = action == GitAction.create
    Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        if (create) {
            OutlinedTextField(git.base, { git.base = it; git.preview = null }, label = { Text("Base (repository default)") }, singleLine = true, enabled = !git.busy)
            OutlinedTextField(git.head, { git.head = it; git.preview = null }, label = { Text("Published head (${s.destination})") }, singleLine = true, enabled = !git.busy)
            TextButton({ git.checkRemote(action) }, enabled = !git.busy) { Text("Check branches and existing PRs") }
        }
        git.preview?.let { p ->
            Text("GitHub · @${p.account}", style = MaterialTheme.typography.titleMedium)
            Text("Head · ${p.headRepository}/${p.headRef} · ${p.headOid.take(10).ifEmpty { "new" }}")
            if (create) {
                Text("Base · ${p.baseRepository}/${p.baseRef} · ${p.baseOid.take(10)}")
                Text("Only published commits are included.")
                OutlinedTextField(git.title, { git.title = it }, label = { Text("Title") }, enabled = !git.busy)
                OutlinedTextField(git.body, { git.body = it }, label = { Text("Description") }, minLines = 3, enabled = !git.busy)
                TextButton({
                    git.title = p.headRef.replace('-', ' ')
                    git.body = "Merge ${p.headRepository}:${p.headRef} into ${p.baseRepository}:${p.baseRef}."
                }, enabled = git.title.isEmpty() && git.body.isEmpty() && !git.busy) { Text("Generate from branches") }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(git.draft, { git.draft = it }, enabled = !git.busy)
                    Text("Open as draft")
                }
            } else {
                Text("Push ${s.head.take(10)} to ${s.remote}/${s.destination}")
                if (action == GitAction.publish) Text("Set this branch as upstream.")
            }
            Button({
                git.send(if (create) GitRequest(action, s.snapshot, guard = p.guard, base = p.baseRef,
                    head = p.headRef, title = git.title, message = git.body, draft = git.draft)
                else GitRequest(action, s.snapshot, guard = p.guard))
            }, enabled = !git.locked && (!create || git.title.isNotBlank())) {
                Text(when {
                    create -> if (git.draft) "Create draft PR" else "Create PR"
                    action == GitAction.publish -> "Publish branch"
                    else -> "Push reviewed commit"
                })
            }
        }
    }
}
