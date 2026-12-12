package org.sheprd.remote.net

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import org.sheprd.remote.data.FleetController

@Serializable
data class MoveRequest(
    val action: String,
    val pane: String? = null,
    val source: String? = null,
    val target: String? = null,
    val job: String? = null,
    val choice: Int? = null,
    val clone: Boolean? = null,
)

@Serializable
data class MoveReply(
    val phase: String,
    val member: String? = null,
    val target: String? = null,
    val destination: String? = null,
    val job: String? = null,
    val error: String? = null,
    val review: Review? = null,
) {
    @Serializable
    data class Review(
        val snapshot: Snapshot,
        val places: List<Place>,
        val bytes: Long,
        val messages: List<String>,
        val total: Int,
        val agent: String,
    )

    @Serializable
    data class Place(val repository: String, val branch: String, val clone: Boolean)

    @Serializable
    data class Snapshot(
        val origin: String,
        val head: String,
        val branch: String,
        val commits: List<String>,
        val staged: List<String>,
        val unstaged: List<String>,
        @SerialName("new_files") val newFiles: List<String>,
    )

    val running get() = canCancel || phase in listOf("verifying", "cancelling", "activating", "receiving")
    val canCancel get() = phase == "checking" || phase == "copying"
    val progress get() = when (phase) {
        "checking" -> "Checking the chat and local changes…"
        "copying" -> "Transferring commits and local changes…"
        "cancelling" -> "Canceling the transfer…"
        "verifying" -> "Preparing the new worktree and checking the agent…"
        "activating" -> "Activating the destination chat…"
        else -> "Waiting for the original computer…"
    }
}

internal suspend fun FleetController.moveChat(device: String, req: MoveRequest): MoveReply {
    val (client, bearer) = sessionFor(device)
    return client.moveChat(req, bearer)
}
