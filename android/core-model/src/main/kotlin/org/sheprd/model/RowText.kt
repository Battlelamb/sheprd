package org.sheprd.model

import java.util.Locale
import kotlin.math.abs

/** How a chat row's preview line should be adorned. */
enum class ChatDetailKind {
    PLAIN,
    SUMMARY,
    SUMMARY_FAILED,
}

/** Resolved preview line for a chat row. */
data class ChatDetail(
    val kind: ChatDetailKind,
    val text: String,
)

/** One segment of an agent row's quiet metadata footer (`worktree · host`). */
data class PlacePart(
    val text: String,
    val merged: Boolean = false,
)

/** Whether a list row's metadata footer should show its workspace and/or computer name. */
data class PlaceVisibility(
    val showsWorkspace: Boolean,
    val showsComputer: Boolean,
)

/**
 * Shared text and status-rail rules for agent list rows (Home and Workspace Detail),
 * mirroring iOS `RowText` and `StatusRail`.
 */
object RowText {
    /**
     * Status drawn by a row's leading status rail: blocked (or asking), working,
     * and done show a rail; idle and unknown stay clean so active rows stand out.
     */
    fun railStatus(status: Home.AgentStatus, asking: Boolean = false): Home.AgentStatus? {
        val shown = if (asking) Home.AgentStatus.BLOCKED else status
        return when (shown) {
            Home.AgentStatus.BLOCKED,
            Home.AgentStatus.WORKING,
            Home.AgentStatus.DONE,
            -> shown
            Home.AgentStatus.IDLE,
            Home.AgentStatus.UNKNOWN,
            -> null
        }
    }

    /** Rail presence means unread, even if the agent has no active status. */
    fun unreadRail(status: Home.AgentStatus, unread: Boolean): Home.AgentStatus? =
        if (unread) railStatus(status) ?: Home.AgentStatus.DONE else null

    /**
     * Whether a linked chat has not received its first prompt yet: no title,
     * no first prompt, no reply, no turn timestamps, and not waiting or working.
     */
    fun awaitsFirstPrompt(chat: Home.ChatRow): Boolean {
        val summary = chat.summary ?: return false
        if (summary.question != null || chat.status == Home.AgentStatus.WORKING || summary.status == TranscriptStatus.Working) {
            return false
        }
        return chat.title.isBlank() &&
            summary.firstPrompt.isNullOrBlank() &&
            summary.lastText.isNullOrBlank() &&
            summary.turnStartedMs == null &&
            summary.lastTurnEndedMs == null
    }

    /** Chat row title: explicit title, else first prompt, else agent name. */
    fun title(item: ChatItem): String = title(item.chat)

    fun title(chat: Home.ChatRow): String {
        val explicit = chat.title.trim()
        if (explicit.isNotEmpty()) return explicit
        val prompt = chat.summary?.firstPrompt?.trim().orEmpty()
        if (prompt.isNotEmpty()) return AgentMessage.rowLine(prompt).ifBlank { prompt }
        val agent = chat.agent?.trim().orEmpty()
            .replaceFirstChar { if (it.isLowerCase()) it.titlecase(Locale.getDefault()) else it.toString() }
        if (awaitsFirstPrompt(chat)) {
            return if (agent.isEmpty()) "New chat" else "New $agent chat"
        }
        return agent.ifEmpty { "Chat" }
    }

    /** Full-width preview line under a chat row's title. */
    fun chatDetail(item: ChatItem): ChatDetail {
        val summary = if (item.question == null) item.chat.summary?.rowSummary else null
        return when (summary) {
            is Home.RowSummary.Ready -> ChatDetail(ChatDetailKind.SUMMARY, summary.text)
            is Home.RowSummary.Pending -> ChatDetail(ChatDetailKind.SUMMARY, "Summarizing…")
            is Home.RowSummary.Failed -> ChatDetail(ChatDetailKind.SUMMARY_FAILED, "No summary: ${summary.reason}")
            is Home.RowSummary.Other, null -> {
                if (awaitsFirstPrompt(item.chat)) {
                    ChatDetail(ChatDetailKind.PLAIN, "Waiting for your first prompt")
                } else {
                    val said = (item.question?.title ?: item.chat.summary?.lastText?.let { AgentMessage.rowLine(it) })
                        ?.trim()
                        ?.takeIf { it.isNotEmpty() }
                    val fallback = if (item.working) "Working…" else "No messages yet"
                    ChatDetail(ChatDetailKind.PLAIN, said ?: fallback)
                }
            }
        }
    }

    /**
     * Preview line for a terminal agent row. When grouped under its workspace
     * (`showsWorkspace == false`), keeps a meaningful custom tab label ahead of
     * the screen preview while omitting purely numeric or duplicate tab labels.
     */
    fun terminalPreview(item: TerminalItem, showsWorkspace: Boolean): String {
        val preview = item.agent?.preview?.trim()?.takeIf { it.isNotEmpty() }
        val parts = buildList {
            if (!showsWorkspace) {
                val label = item.terminal.label.trim()
                if (label.isNotEmpty() && !label.all { it.isDigit() } && label != item.title) {
                    add(label)
                }
            }
            if (preview != null) add(preview)
        }
        if (parts.isNotEmpty()) return parts.joinToString(" · ")
        return if (item.working) "Working…" else "Terminal"
    }

    /**
     * Determines whether Home rows need workspace and/or computer labels in their
     * metadata footer, collapsing labels already shown by the section header or filter.
     */
    fun placeVisibility(sort: AgentSort, machineCount: Int, filteredByDevice: Boolean): PlaceVisibility {
        val showsWorkspace = sort != AgentSort.WORKSPACE
        val showsComputer = sort != AgentSort.WORKSPACE &&
            sort != AgentSort.COMPUTER &&
            !filteredByDevice &&
            machineCount > 1
        return PlaceVisibility(showsWorkspace = showsWorkspace, showsComputer = showsComputer)
    }

    /** Worktree and host parts for a row's metadata footer (empty when hidden). */
    fun placeParts(
        computerName: String,
        workspace: Home.Workspace,
        showsWorkspace: Boolean,
        showsComputer: Boolean,
    ): List<PlacePart> = buildList {
        if (showsWorkspace && workspace.label.isNotBlank()) {
            add(PlacePart(text = workspace.label, merged = workspace.merged))
        }
        if (showsComputer && computerName.isNotBlank()) {
            add(PlacePart(text = computerName, merged = false))
        }
    }

    /** How long ago [timestampMs] was, as a row's trailing time: `now`, `3m`, `2h`, `5d`; empty without one. */
    fun age(timestampMs: Long, nowMs: Long): String {
        if (timestampMs <= 0L) return ""
        val seconds = abs(nowMs - timestampMs) / 1000L
        return when {
            seconds < 60L -> "now"
            seconds < 3600L -> "${seconds / 60L}m"
            seconds < 86_400L -> "${seconds / 3600L}h"
            else -> "${seconds / 86_400L}d"
        }
    }

    /** Compact elapsed duration for a working turn (`0:05`, `1:35`, `1:02:15`). */
    fun elapsedTimerLabel(startedMs: Long, nowMs: Long): String {
        val totalSec = ((nowMs - startedMs) / 1000L).coerceAtLeast(0L)
        val hours = totalSec / 3600L
        val minutes = (totalSec % 3600L) / 60L
        val seconds = totalSec % 60L
        return if (hours > 0L) {
            String.format(Locale.US, "%d:%02d:%02d", hours, minutes, seconds)
        } else {
            String.format(Locale.US, "%d:%02d", minutes, seconds)
        }
    }
}
