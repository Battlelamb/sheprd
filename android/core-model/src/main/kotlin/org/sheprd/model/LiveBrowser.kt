package org.sheprd.model

import kotlinx.serialization.Serializable

@Serializable
data class BrowserRequest(val session: String, val workspace: String, val frame: Long, val action: BrowserAction) {
    override fun toString() = "BrowserRequest(private)"
}

@Serializable
data class BrowserAction(
    val kind: String, val x: Int? = null, val y: Int? = null, val dy: Int? = null,
    val text: String? = null, val url: String? = null, val accept: Boolean? = null,
) {
    override fun toString() = "BrowserAction($kind)"
}

@Serializable
data class BrowserReply(val state: String, val control: Boolean? = null, val frame: Long? = null, val jpeg: String? = null,
    val kind: String? = null, val origin: String? = null, val message: String? = null) {
    override fun toString() = "BrowserReply($state)"
}

// Unchanged polling replies also replace the stamp. Never retarget a touch.
object BrowserInput {
    fun accepts(start: Long, current: Long, inFlight: Boolean, queued: Boolean): Boolean =
        start > 0 && start == current && !inFlight && !queued
}
