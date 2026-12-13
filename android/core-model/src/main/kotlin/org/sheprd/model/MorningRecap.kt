package org.sheprd.model

import java.security.MessageDigest
import kotlinx.serialization.Serializable

/** Home badges at departure and on return. All times are Unix seconds.
 * Only digests are written to preferences, never repository names or URLs. */
@Serializable
data class MorningRecap(
    private val left: Snapshot? = null,
    private val baseline: Snapshot? = null,
    private val collectUntil: Long = 0,
    private val offered: Set<String>? = null,
    val snoozedUntil: Long? = null,
    val seen: Boolean = false,
    val animated: Boolean = false,
) {
    @Serializable
    data class Snapshot(val date: Long, val badges: Set<String>)

    data class Item(val pull: AlertPullRequest, val tone: Home.PullRequest.Tone, val desktopSeen: Long?) {
        val id get() = pull.url.lowercase()
        fun digest(): String {
            val bytes = MessageDigest.getInstance("SHA-256").digest((id + " " + tone.wire).toByteArray())
            return java.util.Base64.getEncoder().encodeToString(bytes)
        }
    }

    val since get() = baseline?.date

    fun leave(now: Long, items: List<Item>) = copy(
        left = Snapshot(now, items.mapTo(mutableSetOf()) { it.digest() }),
        baseline = if (seen && snoozedUntil == null) null else baseline,
    )

    fun resume(now: Long): MorningRecap = when {
        snoozedUntil != null && now >= snoozedUntil -> copy(left = null, seen = false, animated = false, snoozedUntil = null)
        snoozedUntil == null && left != null && now - left.date >= DELAY -> MorningRecap(baseline = left, collectUntil = now + 120)
        else -> copy(left = null)
    }

    // Freeze the offered badges. Later changes belong to the next return.
    fun present(items: List<Item>, opened: Boolean = false) = copy(
        offered = items.mapTo(mutableSetOf()) { it.digest() },
        seen = seen || opened,
        animated = true,
    )
    fun later(now: Long) = copy(snoozedUntil = now + DELAY)

    fun changes(items: List<Item>, now: Long): List<Item> {
        if (baseline == null || snoozedUntil != null || (offered == null && now > collectUntil)) return emptyList()
        val reviewed = items.filter { (it.desktopSeen ?: 0) >= baseline.date }.mapTo(mutableSetOf()) { it.id }
        return items.filter {
            val digest = it.digest()
            it.id !in reviewed && (offered?.contains(digest) ?: (digest !in baseline.badges))
        }
            .distinctBy { it.id }.sortedBy { it.tone == Home.PullRequest.Tone.READY }
    }

    companion object {
        const val DELAY = 4 * 3600L

        fun item(badge: Home.PullRequest, desktopSeen: Long?): Item? {
            when (badge.tone) {
                Home.PullRequest.Tone.ATTENTION, Home.PullRequest.Tone.HELD, Home.PullRequest.Tone.READY -> Unit
                else -> return null
            }
            val pull = AlertPullRequest.parse(badge.url) ?: return null
            if (pull.number.toLong() != badge.number) return null
            return Item(pull, badge.tone, desktopSeen)
        }
    }
}
