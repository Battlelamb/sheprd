package org.sheprd.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/**
 * What the last workspace a phone made on a computer was made with (`recent_workspace` in its home,
 * `PUT /api/v2/new/recent`; matches iOS `RecentWorkspace`). Its branch, title, and prompt were its
 * own and are not kept. Defaults are blank, as [SheprdJson] leaves a default out of what it sends.
 */
@Serializable
data class RecentWorkspace(
    val folder: String,
    /** The repository of [folder], by the name every computer knows it by. */
    val project: String = "",
    /** What it started from: [START_FOLDER], [START_NEW_BRANCH], or a repository source. */
    val start: String = "",
    /** What its first pane ran: `chat`, or `shell`. */
    val opens: String = "",
    val agent: String = "",
    /** The computer was chosen for its room, which only iOS offers. */
    @SerialName("least_busy") val leastBusy: Boolean = false,
    /** When it was made: by the computer's clock once it has answered. */
    @SerialName("updated_ms") val updatedMs: Long = 0,
    val backend: String? = null,
    val terminal: String? = null,
) {
    /** A workspace made on one computer, by the id this phone has there: the phone's own, so computers are not told it. */
    @Serializable
    data class Made(val device: String, val workspace: RecentWorkspace) {
        /**
         * The folder to offer on [device]: the same one on the same computer, else where that
         * computer has the project. Null when it no longer offers either.
         */
        fun folder(device: String, options: NewOptions, home: Home?): String? {
            val offered = options.folders
            if (device == this.device && workspace.folder in offered) return workspace.folder
            val checkouts = home?.workspaces.orEmpty().filter { it.worktree?.label == workspace.project }
            val checkout = (checkouts.firstOrNull { it.worktree?.linked == false } ?: checkouts.firstOrNull())?.cwd
            if (checkout != null && checkout in offered) return checkout
            return offered.firstOrNull { nameOf(it) == workspace.project }
        }
    }

    companion object {
        const val START_FOLDER = "folder"
        const val START_NEW_BRANCH = "new_branch"
        const val OPENS_CHAT = "chat"

        /**
         * The last workspace made from any phone: the latest of those the computers tell of and
         * [local], kept here for computers too old to.
         */
        fun latest(local: Made?, homes: List<Pair<String, Home?>>): Made? {
            val told = homes.mapNotNull { (device, home) -> home?.recentWorkspace?.let { Made(device, it) } }
            return (told + listOfNotNull(local)).maxByOrNull { it.workspace.updatedMs }
        }

        /** Both New Workspace and the share target use the choices actually sent. */
        fun fromRequest(device: String, request: NewWorkspaceRequest, home: Home?, start: String, preferred: String?) =
            Made(device, RecentWorkspace(
                folder = request.cwd,
                project = project(request.cwd, home),
                start = start,
                opens = request.opens ?: OPENS_CHAT,
                backend = request.backend ?: preferred,
                terminal = request.terminal,
                agent = request.agent,
                updatedMs = System.currentTimeMillis(),
            ))

        /** The name of the repository in [folder], as [home] knows it, else the folder's own. */
        fun project(folder: String, home: Home?): String =
            home?.workspaces?.firstOrNull { it.cwd == folder }?.worktree?.label?.takeIf { it.isNotEmpty() }
                ?: nameOf(folder)

        private fun nameOf(path: String) = path.trimEnd('/').substringAfterLast('/')
    }
}
