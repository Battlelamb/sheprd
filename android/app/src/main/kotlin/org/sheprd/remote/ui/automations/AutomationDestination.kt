package org.sheprd.remote.ui.automations

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import org.sheprd.model.*
import org.sheprd.remote.ui.design.SectionHeader

@Composable
internal fun AutomationDestination(spaces: List<AutomationTarget>, draft: AutomationDraft, change: (AutomationDraft) -> Unit) {
    val fixed = draft.binding
    val choices = spaces.filter { it.branch != null }
    val labels = listOf("Each open workspace") + choices.mapIndexed { i, t -> "${i+1} · ${t.label} · ${t.cwd}" }
    val target = choices.singleOrNull { fixed != null && it.workspace == fixed.workspace && it.cwd == fixed.cwd && it.branch == fixed.branch }
    Choice("Run in", target?.label ?: if (fixed == null) labels.first() else "Unavailable", labels) {
        val t = choices.getOrNull(labels.indexOf(it) - 1)
        change(draft.copy(binding = t?.destination(), reuse = false))
    }
    if (fixed == null) return
    val chats = target?.chats.orEmpty().filter { it.agent == draft.agent }
    val options = listOf("New chat each run") + chats.map { "Continue · ${it.description}" }
    val selected = chats.singleOrNull { it.id == fixed.chat }
    Choice("Conversation", selected?.description ?: if (fixed.chat == null) options.first() else "Unavailable", options) {
        change(draft.copy(binding = fixed.copy(chat = chats.getOrNull(options.indexOf(it) - 1)?.id)))
    }
    Text("Runs pause if the workspace, branch or conversation changes. Existing chats keep their context, model and permissions. Busy chats queue scheduled prompts.")
}

@Composable
internal fun WatchOptions(inventory: AutomationInventory, draft: AutomationDraft, watch: AutomationWatch, change: (AutomationWatch) -> Unit) {
    val binding = draft.binding ?: return
    SectionHeader("github.com/${watch.slug} #${watch.number}")
    Text("${binding.cwd} · ${binding.branch}")
    inventory.targets.flatMap { it.chats }.firstOrNull { it.id == binding.chat }?.let {
        Text("${it.agent} · ${it.description}")
    }
    Text("The computer checks GitHub every minute after desktop approval. It follows new commits and stops on merge or close.")
    SectionHeader("Wake this chat for")
    Event("First failure or all checks passed", watch.checks) { change(watch.copy(checks = it)) }
    Event("New reviews by others", watch.reviews) { change(watch.copy(reviews = it)) }
    Event("Merge conflicts", watch.conflicts) { change(watch.copy(conflicts = it)) }
    Event("PR was merged", watch.merged) { change(watch.copy(merged = it)) }
    SectionHeader("Message after the PR number, revision and status")
    Text(draft.task)
    Text("One message when idle. Uses tokens and existing chat permissions. No logs or review text are sent.")
}

@Composable
private fun Event(label: String, checked: Boolean, change: (Boolean) -> Unit) {
    ListItem(headlineContent = { Text(label) }, trailingContent = {
        Switch(checked = checked, onCheckedChange = change, modifier = Modifier.semantics { contentDescription = label })
    })
}
