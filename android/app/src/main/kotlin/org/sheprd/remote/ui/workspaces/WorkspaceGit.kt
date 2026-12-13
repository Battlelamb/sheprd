package org.sheprd.remote.ui.workspaces

import android.content.SharedPreferences
import androidx.compose.runtime.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.sheprd.model.*
import org.sheprd.remote.data.FleetController

/** A pending id survives recreation. Only a receipt lookup may resolve it automatically. */
internal class WorkspaceGit(
    private val key: WorkspaceKey,
    private val fleet: FleetController,
    private val scope: CoroutineScope,
    private val prefs: SharedPreferences,
) {
    private val slot = "${key.device.length}:${key.device}:${key.workspace}"
    var status by mutableStateOf<GitStatus?>(null)
    var pending by mutableStateOf(prefs.getString(slot, null))
    var stale by mutableStateOf(false)
    var notice by mutableStateOf("")
    var step by mutableStateOf("")
    var page by mutableStateOf<GitAction?>(null)
    var file by mutableStateOf<GitEntry?>(null)
    var staged by mutableStateOf(false)
    var patch by mutableStateOf("")
    var commits by mutableStateOf<List<GitHistoryItem>>(emptyList())
    var offset by mutableIntStateOf(0)
    var message by mutableStateOf("")
    var title by mutableStateOf("")
    var body by mutableStateOf("")
    var base by mutableStateOf("")
    var head by mutableStateOf("")
    var draft by mutableStateOf(true)
    var preview by mutableStateOf<GitPreview?>(null)
    var handoff by mutableStateOf<GitPullHandoff?>(null)
    var confirm by mutableStateOf<GitRequest?>(null)
    var acknowledge by mutableStateOf(false)
    private var generation = 0
    val busy get() = step.isNotEmpty()
    val locked get() = stale || busy || pending != null || status?.blocked != false

    private suspend fun call(r: GitRequest): GitReply {
        check(!DemoData.owns(key.device))
        val (client, bearer) = fleet.sessionFor(key.device)
        return client.git(key.workspace, r, bearer)
    }

    fun refresh() {
        if (busy || DemoData.owns(key.device)) return
        val stamp = ++generation
        pending = prefs.getString(slot, null)
        scope.launch {
            val result = try {
                call(GitRequest(GitAction.status))
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                null // Old hosts retain Changes and checks.
            }
            if (generation != stamp) return@launch
            stale = result == null && status != null
            if (!stale) status = result?.status?.takeIf { it.version == 1 }
            preview = null
            page = null
            confirm = null
            if (result?.failed == true) notice = result.message
        }
    }

    fun clear() {
        prefs.edit().remove(slot).apply()
        pending = null
        acknowledge = false
        status = null
        refresh()
    }

    fun send(request: GitRequest) {
        if (busy) return
        val a = request.action
        if (a.writes) {
            if (locked || request.snapshot != status?.snapshot || prefs.contains(slot)) {
                notice = "Refresh Git state before continuing."
                return
            }
            pending = request.id
        }
        generation++
        step = when (a) {
            GitAction.commit -> "Committing staged files · Check signing on the computer"
            GitAction.preview -> "Checking GitHub account and refs"
            GitAction.fetch -> "Fetching remote branches"
            GitAction.push, GitAction.publish -> "Pushing reviewed commit"
            GitAction.create -> "Creating pull request"
            GitAction.fastForward -> "Fast-forwarding checkout"
            GitAction.receipt -> "Checking operation"
            GitAction.detail, GitAction.history, GitAction.diff -> "Reading changes"
            else -> "Updating files"
        }
        notice = ""
        val resolving = a.writes || a == GitAction.receipt
        scope.launch {
            try {
                if (a.writes) check(withContext(Dispatchers.IO) {
                    prefs.edit().putString(slot, request.id).commit()
                })
                val reply = call(request)
                if (resolving && !reply.unknown && prefs.getString(slot, null) == request.id) {
                    prefs.edit().remove(slot).apply()
                    pending = null
                }
                reply.pull?.takeIf { it.valid }?.let { handoff = it }
                if (resolving) {
                    if (a == GitAction.commit && !reply.failed) message = ""
                    if (a == GitAction.create && !reply.failed) {
                        title = ""
                        body = ""
                        draft = true
                    }
                    notice = reply.message
                    status = null
                    page = null
                } else if (reply.failed) {
                    notice = reply.message
                } else when (a) {
                    GitAction.history -> { commits = reply.history; offset = request.offset }
                    GitAction.diff, GitAction.detail -> patch = reply.message
                    GitAction.preview -> {
                        preview = reply.preview
                        reply.preview?.let { base = it.baseRef; head = it.headRef }
                        if (reply.pull != null) { page = null; notice = reply.message }
                    }
                    else -> Unit
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                notice = if (resolving) "Outcome unknown. Check the operation before continuing."
                    else e.localizedMessage ?: "Cannot read Git state"
                if (resolving) page = null
            } finally {
                step = ""
                if (resolving) refresh()
            }
        }
    }

    fun showFile(f: GitEntry, index: Boolean) {
        val s = status ?: return
        file = f
        staged = index
        patch = ""
        page = GitAction.diff
        send(GitRequest(GitAction.diff, s.snapshot, paths = listOf(f.path), staged = index))
    }

    fun showRemote(action: GitAction) {
        preview = null
        page = action
        if (action != GitAction.create) checkRemote(action)
    }

    fun checkRemote(action: GitAction) {
        val s = status ?: return
        preview = null
        val creating = action == GitAction.create
        send(GitRequest(GitAction.preview, s.snapshot, purpose = action,
            base = if (creating) base else "", head = if (creating) head else ""))
    }
}
