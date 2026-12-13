package org.sheprd.model

import kotlinx.serialization.Serializable
import kotlinx.serialization.SerialName
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import java.util.UUID

@Serializable
data class AutomationInventory(
    val scripts: List<AutomationScript>, val targets: List<AutomationTarget>,
    val repos: List<String>, val running: Boolean, val paused: Boolean,
    val today: Long, val limit: Long, val agents: Int,
) {
    val ready get() = running && !paused
    fun spaces(script: AutomationScript) = targets.filter { script.repo == null || it.repo == script.repo }
}

@Serializable
data class AutomationTarget(val id: String, val workspace: String, val repo: String, val label: String, val cwd: String,
    val branch: String? = null, val chats: List<AutomationConversation> = emptyList())

@Serializable
data class AutomationScript(
    val id: String, val name: String, val hash: String, val state: String,
    val repo: String? = null, val reason: String? = null, val plan: String? = null, val source: String? = null,
    val binding: AutomationBinding? = null,
    val destinationTemplate: AutomationDraft? = null,
    val template: AutomationDraft? = null, val verified: Boolean = false,
    val running: Long? = null, val tokens: Long? = null, val caps: Caps? = null,
    val triggers: List<Trigger>, val last: AutomationRun? = null, val runs: List<AutomationRun> = emptyList(),
) {
    @Serializable
    data class Caps(
        @SerialName("agents_per_run") val agents: Int,
        @SerialName("tokens_per_day") val tokens: Long,
        @SerialName("wall_time_seconds") val seconds: Long,
    )

    @Serializable
    data class Trigger(
        val index: Int, val name: String? = null, val title: String? = null,
        val schedule: String, val zone: String, val next: Long? = null,
        @SerialName("for_each") val input: String? = null, val batch: Boolean = false,
    ) {
        val label get() = listOfNotNull(title ?: name, schedule, zone.takeIf { it.isNotEmpty() }).joinToString(" · ")
        val supported get() = input == null || input == "space"
    }

    val form get() = destinationTemplate ?: template
    val status get() = when {
        running != null -> "running"
        state == "active" && binding?.watch != null -> "watching"
        state == "active" -> last?.state ?: state
        state == "awaiting-approval" -> "needs approval"
        else -> state
    }
    val next get() = triggers.mapNotNull { it.next }.minOrNull()
    val canRun get() = state == "active" && running == null && plan != null && verified
}

@Serializable
data class AutomationRun(
    val id: Long, val started: Long, val state: String, val reason: String,
    val step: Int? = null, val finished: Long? = null, val tokens: Long? = null,
    val detail: String? = null, val trigger: String? = null,
)

/** Submission precedes the first history row. Scheduled runs are unrelated. */
data class PendingAutomationRun(val previous: Long, val remaining: Int = 10) {
    val waiting get() = remaining > 0
    fun afterRefresh(runs: List<AutomationRun>): PendingAutomationRun? =
        if (runs.any { it.id > previous && it.reason == "manual" }) null
        else copy(remaining = (remaining - 1).coerceAtLeast(0))
}

@Serializable
data class AutomationRecord(val run: AutomationRun, val steps: List<Step>) {
    @Serializable
    data class Step(
        val position: Int, val summary: String, val state: String, val log: String,
        val exit: Int? = null, val agent: Agent? = null,
        @SerialName("had_agent") val hadAgent: Boolean = false,
    )
    @Serializable
    data class Agent(val pane: String, val workspace: String, val chat: Boolean)
}

@Serializable
data class AutomationDraft(
    val repo: String,
    val name: String,
    val base: String?,
    val source: String?,
    val task: String,
    val agent: String,
    val kind: String,
    val value: String,
    val days: String,
    val zone: String,
    val reuse: Boolean,
    val binding: AutomationBinding? = null,
) {
    val authorPrompt get() = "Draft a Sheprd automation using the herdr-automations skill. Reply only with the complete Luau source in one code block. Do not write files, register, approve or run anything. Include caps. The host will check the plan separately.\n$task"
    companion object {
        val triggers = mapOf("manual" to "", "at" to "09:00", "every" to "6h", "cron" to "0 9 * * 1-5", "commit" to "90s", "push" to "90s", "pr" to "ci_failed")
        val events = listOf("ci_failed", "check_failed", "ci_passed", "changes_requested", "approved", "conflicts")
    }
}

@Serializable
data class AutomationAnswer(
    val message: String? = null, val source: String? = null, val plan: String? = null,
    val hash: String? = null, val reviewed: String? = null,
)

/** Construct once per confirmation. Even a transport retry must carry the same id. */
fun automationIntent(
    action: String, script: AutomationScript? = null, trigger: Int? = null, target: String? = null,
    draft: AutomationDraft? = null, reviewed: String? = null,
): String = buildJsonObject {
    put("id", UUID.randomUUID().toString())
    put("request", buildJsonObject {
        put("action", action)
        script?.let { put("script", it.id); put("hash", it.hash) }
        if (action == "stop") put("run", requireNotNull(script?.running))
        trigger?.let { put("trigger", it) }
        target?.let { put("target", it) }
        draft?.let { put("draft", SheprdJson.encodeToJsonElement(AutomationDraft.serializer(), it)) }
        reviewed?.let { put("reviewed", it) }
    })
}.toString()

@Serializable
data class AutomationWatch(
    val slug: String, val number: Long, val checks: Boolean, val reviews: Boolean,
    val conflicts: Boolean, val merged: Boolean,
) {
    val selected get() = checks || reviews || conflicts || merged
}

@Serializable
data class AutomationBinding(
    val workspace: String, val cwd: String, val branch: String,
    val chat: String? = null, val watch: AutomationWatch? = null,
)

@Serializable
data class AutomationConversation(val id: String, val pane: String, val agent: String, val label: String) {
    val description get() = "${label.ifBlank { agent }} · $pane"
}

fun AutomationTarget.destination(chat: String? = null, watch: AutomationWatch? = null): AutomationBinding? =
    branch?.takeIf { it.isNotEmpty() }?.let { AutomationBinding(workspace, cwd, it, chat, watch) }

fun AutomationInventory.watchDraft(pane: String, watch: AutomationWatch): AutomationDraft? {
    val target = targets.singleOrNull { t -> t.chats.any { it.pane == pane } } ?: return null
    val chat = target.chats.singleOrNull { it.pane == pane } ?: return null
    val binding = target.destination(chat.id, watch) ?: return null
    return AutomationDraft(target.repo, "watch-${chat.id.take(16)}-${watch.number}", null, null,
        "Summarize this update and wait for me. Do not edit, push, publish or merge.",
        chat.agent, "every", "1m", "weekdays", "", false, binding)
}
