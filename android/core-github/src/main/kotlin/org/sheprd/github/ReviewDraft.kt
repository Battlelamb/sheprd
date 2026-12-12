package org.sheprd.github

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import org.sheprd.model.DiffLine

/** A saved comparison can seed a read-only view. It never grants permission to write. */
@Serializable
data class ReviewSnapshot(
    val target: GitHubPullSummary,
    val response: JsonObject,
    val files: Map<String, List<DiffLine>>,
    val saved: Long = System.currentTimeMillis(),
) {
    constructor(review: HostedReview, patches: Map<String, List<DiffLine>>) :
        this(review.target.copy(publication = null), review.snapshot, patches)

    fun restore(pr: GitHubPullSummary, login: String): HostedReview? {
        if (target.id != pr.id) return null
        return HostedReview(pr, response).takeIf { it.login.equals(login, true) }
    }
}

@Serializable
data class Orphan(val note: InlineComment, val head: String)

@Serializable
data class ReviewDraft(
    val viewer: String, val pull: String, val revision: String,
    val notes: List<InlineComment>, val stale: List<Orphan>, val summary: String, val uncertain: Boolean,
) {
    val empty get() = notes.isEmpty() && stale.isEmpty() && summary.isEmpty() && !uncertain

    fun reconcile(review: HostedReview): ReviewDraft? {
        if (viewer != review.viewer || pull != review.id) return null
        if (revision == review.revision) return this
        return copy(revision = review.revision, notes = emptyList(),
            stale = stale + notes.map { Orphan(it, revision.substringAfterLast('\u0000')) })
    }

    /** Combine edits made on a lease with a phone draft once, before autosave. */
    fun restoring(saved: ReviewDraft?, review: HostedReview): ReviewDraft? {
        val live = reconcile(review) ?: return null
        val disk = saved?.reconcile(review) ?: return live
        val combined = live.notes.toMutableList()
        val displaced = (live.stale + disk.stale).toMutableSet()
        for (note in disk.notes) {
            if (note in combined) continue
            if (combined.any { it.path == note.path && it.side == note.side && it.line == note.line }) {
                displaced += Orphan(note, review.head)
            } else combined += note
        }
        return live.copy(notes = combined, stale = displaced.toList(), uncertain = live.uncertain || disk.uncertain,
            summary = listOf(disk.summary, live.summary).filter { it.isNotEmpty() }.distinct().joinToString("\n\n"))
    }

    fun attach(old: Orphan, anchor: InlineComment, current: HostedReview): ReviewDraft? {
        if (old !in stale || viewer != current.viewer || pull != current.id || revision != current.revision ||
            anchor.path !in current.files || anchor.line <= 0 || anchor.side !in setOf("LEFT", "RIGHT") ||
            notes.any { it.path == anchor.path && it.side == anchor.side && it.line == anchor.line }) return null
        return copy(notes = notes + anchor.copy(body = old.note.body), stale = stale - old)
    }
}
