package org.sheprd.remote.ui.home

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ChatBubbleOutline
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlinx.serialization.builtins.nullable
import org.sheprd.model.AgentLabels
import org.sheprd.model.AgentLabels.Scope
import org.sheprd.model.HomeRow
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.net.RemoteStatusException
import org.sheprd.remote.ui.components.jsonSaver
import org.sheprd.remote.ui.design.EditableLabelPill
import org.sheprd.remote.ui.design.TagPill
import org.sheprd.remote.ui.design.Tokens

/** Keep the editor outside lazy rows. A live resort must not dismiss a draft. */
@Composable
internal fun rememberLabelEditor(fleet: FleetController): (HomeRow) -> Unit {
    var draft by rememberSaveable(stateSaver = jsonSaver(AgentLabels.serializer().nullable)) {
        mutableStateOf<AgentLabels?>(null)
    }
    draft?.let { current ->
        val home = remember(current.key) {
            fleet.state.value.machines.firstOrNull { it.computer.device == current.key.device }?.home
        }
        val library = remember(current.key) { home?.let(AgentLabels::library).orEmpty() }
        val count = remember(current.key) { home?.let(current::agentCount) ?: 0 }
        LabelEditor(current, count, library, fleet, update = { draft = it })
    }
    return remember { { row -> draft = AgentLabels.from(row) } }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun LabelEditor(
    draft: AgentLabels,
    count: Int,
    library: List<String>,
    fleet: FleetController,
    update: (AgentLabels?) -> Unit,
) {
    val coroutine = rememberCoroutineScope()
    var saving by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var picker by rememberSaveable { mutableStateOf<Scope?>(null) }
    var rename by rememberSaveable { mutableStateOf<Scope?>(null) }
    var old by rememberSaveable { mutableStateOf("") }
    val colors = MaterialTheme.colorScheme
    val type = MaterialTheme.typography
    ModalBottomSheet(
        onDismissRequest = { if (!saving) update(null) },
        sheetState = rememberModalBottomSheetState(
            skipPartiallyExpanded = true, confirmValueChange = { it != SheetValue.Hidden || !saving },
        ),
        containerColor = colors.surfaceContainerLow,
    ) {
        Row(Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xxl), verticalAlignment = Alignment.CenterVertically) {
            Text("Manage labels", style = type.headlineSmall, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            if (error != null) TextButton(onClick = { update(null) }) { Text("Cancel") }
            if (saving) CircularProgressIndicator(Modifier.size(Tokens.Size.agentIconSmall))
            Button(enabled = !saving, onClick = {
                if (draft.edit == null) {
                    update(null)
                } else {
                    saving = true
                    error = null
                    coroutine.launch {
                        val problem = fleet.saveLabels(draft).exceptionOrNull()
                        saving = false
                        if (problem == null) update(null)
                        else error = when ((problem as? RemoteStatusException)?.statusCode) {
                            404 -> "Update Sheprd on this computer to edit labels."
                            409 -> "The agent, worktree or labels changed. Reopen Manage labels to refresh."
                            else -> problem.message ?: "Could not save labels."
                        }
                    }
                }
            }) { Text("Done") }
        }
        error?.let { Text(it, Modifier.padding(horizontal = Tokens.Space.xxl), color = colors.error) }
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(Tokens.Space.xl),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
        ) {
            for (scope in Scope.entries) {
                if (scope == Scope.WORKTREE && !draft.canShare) continue
                LabelGroup(
                    scope, draft[scope],
                    if (scope == Scope.AGENT) draft.title else "${draft.place} · ${draft.host} · $count " + if (count == 1) "agent" else "agents",
                    enabled = !saving,
                    add = { picker = scope },
                    rename = { if (!saving) { old = it; rename = scope } },
                    remove = { if (!saving) update(draft.replacing(scope, draft[scope] - it)) },
                )
            }
            Text(
                "Tap a label to rename it." + if (draft.canShare) " Worktree changes apply to every agent in this checkout." else "",
                Modifier.padding(horizontal = Tokens.Space.m), color = colors.onSurfaceVariant, style = type.bodySmall,
            )
        }
    }
    picker?.let { scope ->
        LabelPicker(draft, scope, library, cancel = { picker = null }) {
            update(draft.replacing(scope, draft[scope] + it))
            picker = null
        }
    }
    rename?.let { scope ->
        var input by rememberSaveable(old) { mutableStateOf(old) }
        val name = AgentLabels.clean(input)?.takeIf { value ->
            value != old && draft[scope].none { it != old && it.lowercase() == value.lowercase() }
        }
        AlertDialog(
            onDismissRequest = { rename = null },
            title = { Text("Rename label") },
            text = {
                OutlinedTextField(
                    input, onValueChange = { input = it }, singleLine = true,
                    label = { Text("Label name") }, supportingText = { Text("Choose a unique name up to 24 characters.") },
                )
            },
            dismissButton = { TextButton(onClick = { rename = null }) { Text("Cancel") } },
            confirmButton = {
                TextButton(enabled = name != null, onClick = {
                    if (name != null) update(draft.replacing(scope, draft[scope].map { if (it == old) name else it }))
                    rename = null
                }) { Text("Rename") }
            },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LabelGroup(
    scope: Scope,
    names: List<String>,
    detail: String,
    enabled: Boolean,
    add: () -> Unit,
    rename: (String) -> Unit,
    remove: (String) -> Unit,
) {
    val agent = scope == Scope.AGENT
    val colors = MaterialTheme.colorScheme
    val type = MaterialTheme.typography
    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(Tokens.Radius.lg), color = colors.surface) {
        Column(Modifier.padding(horizontal = Tokens.Space.xl).padding(top = Tokens.Space.xl, bottom = Tokens.Space.xs),
            verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
                Box(Modifier.size(Tokens.Size.agentIconLarge).background(colors.primaryContainer, CircleShape), contentAlignment = Alignment.Center) {
                    Icon(if (agent) Icons.Rounded.ChatBubbleOutline else Icons.Rounded.FolderOpen, null, tint = colors.onPrimaryContainer)
                }
                Column(Modifier.weight(1f)) {
                    Text(if (agent) "This agent" else "Worktree", style = type.titleMedium, fontWeight = FontWeight.SemiBold)
                    Text(detail, style = type.bodySmall, color = colors.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                Text("${names.size} / ${AgentLabels.LIMIT}", style = type.labelMedium, color = colors.onSurfaceVariant)
            }
            if (names.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
                    names.forEach { name -> EditableLabelPill(name, { rename(name) }, { remove(name) }) }
                }
            }
            HorizontalDivider(color = colors.outlineVariant)
            TextButton(enabled = enabled && names.size < AgentLabels.LIMIT, onClick = add) {
                Icon(Icons.Rounded.Add, null)
                Text(if (agent) "Add agent label" else "Add worktree label", Modifier.padding(start = Tokens.Space.m))
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun LabelPicker(
    draft: AgentLabels,
    scope: Scope,
    library: List<String>,
    cancel: () -> Unit,
    add: (List<String>) -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    var picked by rememberSaveable { mutableStateOf(listOf<String>()) }
    val options = remember(query, draft, library) { draft.suggestions(scope, library, query) }
    val count = draft[scope].size + picked.size
    val full = count >= AgentLabels.LIMIT
    val name = AgentLabels.clean(query)
    ModalBottomSheet(onDismissRequest = cancel, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.xxl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(if (scope == Scope.AGENT) "Add agent label" else "Add worktree label",
                    Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                Button(enabled = picked.isNotEmpty(), onClick = { add(picked) }) { Text("Add (${picked.size})") }
            }
            Text("$count of ${AgentLabels.LIMIT} · " + if (scope == Scope.AGENT) draft.title else draft.place,
                style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            OutlinedTextField(
                query, onValueChange = { query = it }, modifier = Modifier.fillMaxWidth(), singleLine = true,
                placeholder = { Text("Find or create a label") }, leadingIcon = { Icon(Icons.Rounded.Search, null) },
                shape = CircleShape,
            )
            when {
                name == null && query.isNotEmpty() -> Text("Use 1–24 printable characters.")
                name != null && draft[scope].any { it.lowercase() == name.lowercase() } -> Text("Already added")
                name != null && options.none { it.lowercase() == name.lowercase() } ->
                    TextButton(enabled = !full, onClick = { add(picked + name) }) {
                        Icon(Icons.Rounded.Add, null)
                        Text("Create “$name”")
                    }
            }
            Text("Other labels on ${draft.host}", style = MaterialTheme.typography.labelLarge)
            LazyColumn(Modifier.fillMaxWidth().heightIn(min = 160.dp, max = 380.dp)) {
                if (options.isEmpty()) item {
                    Text(
                        if (query.isEmpty()) "Type a name to create a label." else "No matching labels.",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                items(options, key = { it }) { tag ->
                    val selected = tag in picked
                    Row(
                        Modifier.fillMaxWidth().toggleable(selected, enabled = selected || !full, role = Role.Checkbox) {
                            picked = if (it) picked + tag else picked - tag
                        }.heightIn(min = Tokens.Size.tapTargetAndroid),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(checked = selected, onCheckedChange = null, enabled = selected || !full)
                        Spacer(Modifier.size(Tokens.Space.l))
                        TagPill(tag)
                    }
                }
            }
        }
    }
}
