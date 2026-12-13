package org.sheprd.model

import java.util.UUID
import kotlinx.serialization.Serializable

@Serializable
enum class GitAction {
    status, diff, history, detail, preview, receipt,
    stage, unstage, discard, commit, fetch, fastForward, push, publish, create;

    val writes: Boolean get() = when (this) {
        status, diff, history, detail, preview, receipt -> false
        else -> true
    }
}

@Serializable
data class GitRequest(
    val action: GitAction,
    val snapshot: String = "",
    val id: String = if (action.writes) UUID.randomUUID().toString() else "",
    val paths: List<String> = emptyList(),
    val staged: Boolean = false,
    val offset: Int = 0,
    val revision: String = "",
    val message: String = "",
    val title: String = "",
    val draft: Boolean = false,
    val base: String = "",
    val head: String = "",
    val purpose: GitAction? = null,
    val guard: String = "",
)

@Serializable
data class GitStatus(
    val version: Int, val snapshot: String, val branch: String, val worktree: String,
    val head: String, val author: String, val upstream: String, val tip: String,
    val remote: String, val destination: String,
    val ahead: Int, val behind: Int, val blocked: Boolean, val github: Boolean,
    val files: List<GitEntry>,
) {
    val staged get() = files.filter { !it.conflict && it.staged.isNotEmpty() }
    val unstaged get() = files.filter { !it.conflict && it.unstaged.isNotEmpty() }
    val canAdvance get() = !blocked && files.isEmpty() && behind > 0 && ahead == 0 && tip.isNotEmpty()
    val canPush get() = !blocked && github && tip.isNotEmpty() && ahead > 0 && behind == 0

    /** Interactive review supplies the snapshot and side of the displayed file. */
    fun reviewAction(path: String, staged: Boolean, snapshot: String): GitRequest? {
        if (blocked || version != 1 || snapshot != this.snapshot) return null
        if ((if (staged) this.staged else unstaged).none { it.path == path }) return null
        return GitRequest(if (staged) GitAction.unstage else GitAction.stage, snapshot, paths = listOf(path))
    }
}

@Serializable
data class GitEntry(val path: String, val staged: String, val unstaged: String, val conflict: Boolean)

@Serializable
data class GitHistoryItem(val id: String, val subject: String, val author: String, val date: String)

@Serializable
data class GitPreview(
    val guard: String, val account: String, val baseRepository: String, val headRepository: String,
    val baseRef: String, val headRef: String, val baseOid: String, val headOid: String,
)

@Serializable
data class GitReply(
    val message: String, val status: GitStatus? = null, val preview: GitPreview? = null,
    val history: List<GitHistoryItem>, val pull: GitPullHandoff? = null,
    val failed: Boolean, val unknown: Boolean,
)
