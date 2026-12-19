package org.sheprd.remote.ui.settings.vault

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import org.sheprd.remote.ui.design.SettingsFootnote
import org.sheprd.remote.ui.design.SettingsSectionHeader
import org.sheprd.remote.vault.VaultBusy
import org.sheprd.remote.vault.VaultFailure
import org.sheprd.remote.vault.VaultUiState
import org.sheprd.vault.SecretValue
import org.sheprd.vault.VaultDraft
import org.sheprd.vault.VaultEntry
import org.sheprd.vault.VaultProblem
import org.sheprd.vault.VaultRules
import org.sheprd.vault.VaultScope

/** Adds a record when [entry] is null, else edits it. Values are only ever typed, never prefilled. */
@Composable
internal fun VaultEditor(
    entry: VaultEntry?,
    state: VaultUiState,
    computers: List<VaultComputer>,
    onSave: (VaultDraft) -> Unit,
    onDelete: (String) -> Unit,
    onReveal: (String, (SecretValue) -> Unit) -> Unit,
    onEnroll: () -> Unit,
    onClose: () -> Unit,
    locations: @Composable (VaultEntry, Boolean) -> Unit = { _, _ -> },
) {
    var name by remember(entry?.id) { mutableStateOf(entry?.name.orEmpty()) }
    var label by remember(entry?.id) { mutableStateOf(entry?.label.orEmpty()) }
    var note by remember(entry?.id) { mutableStateOf(entry?.note.orEmpty()) }
    var scope by remember(entry?.id) { mutableStateOf(entry?.scope ?: VaultScope()) }
    // The repository URL typed but not added yet: Save keeps it.
    var repositoryInput by remember(entry?.id) { mutableStateOf("") }
    // Deliberately `remember`, not `rememberSaveable`: a value must never reach the saved-state Bundle.
    var value by remember(entry?.id) { mutableStateOf("") }
    var attempted by remember(entry?.id) { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }

    val busy = state.busy
    val saving = busy?.action == VaultBusy.Action.SAVING
    val deleting = busy?.action == VaultBusy.Action.DELETING
    val editable = busy == null || busy.action == VaultBusy.Action.REVEALING
    val draft = VaultDraft(
        name = name,
        label = label,
        note = note,
        scope = VaultFormatting.withPendingRepository(scope, repositoryInput),
        value = if (entry != null && value.isEmpty()) null else SecretValue(value),
    )
    val problems = remember(draft, state.file) { VaultRules.problems(draft.normalized(), state.file, entry?.id) }
    val shown = if (attempted) problems else problems.filterTo(mutableSetOf()) { it.showsWhileTyping(name, value, label, note) }
    fun errorFor(vararg kinds: VaultProblem): String? = kinds.firstOrNull { it in shown }?.let(VaultFormatting::problem)

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = if (entry == null) "New Secret" else entry.name,
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.SemiBold,
                fontFamily = if (entry == null) FontFamily.Default else FontFamily.Monospace,
            )
            TextButton(onClick = onClose) { Text("Cancel") }
        }
        state.failure?.let { FailureBanner(it, onEnroll = onEnroll, onDismiss = {}) }
        errorFor(VaultProblem.TOO_MANY_ENTRIES)?.let { Text(it, color = MaterialTheme.colorScheme.error) }

        SettingsSectionHeader(title = "Secret")
        OutlinedTextField(
            value = name,
            onValueChange = { name = it },
            modifier = Modifier.fillMaxWidth(),
            label = { Text("Name") },
            placeholder = { Text("GITHUB_TOKEN") },
            singleLine = true,
            enabled = editable,
            textStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace),
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false),
            isError = errorFor(VaultProblem.NAME_INVALID, VaultProblem.NAME_TOO_LONG, VaultProblem.NAME_TAKEN) != null,
            supportingText = {
                Text(
                    errorFor(VaultProblem.NAME_INVALID, VaultProblem.NAME_TOO_LONG, VaultProblem.NAME_TAKEN)
                        ?: "The environment variable it becomes.",
                )
            },
        )
        VaultValueField(
            value = value,
            isNew = entry == null,
            error = errorFor(VaultProblem.VALUE_BLANK, VaultProblem.VALUE_TOO_LARGE),
            enabled = editable,
            onValueChange = { value = it },
        )
        if (entry != null) {
            VaultRevealCard(
                waiting = busy?.action == VaultBusy.Action.REVEALING,
                enabled = busy == null,
                onReveal = { onRevealed -> onReveal(entry.id, onRevealed) },
            )
        }

        if (entry != null) locations(entry, draft.normalized() == VaultDraft(entry.name, entry.label, entry.note, entry.scope))
        SettingsSectionHeader(title = "Details")
        OutlinedTextField(
            value = label,
            onValueChange = { label = it },
            modifier = Modifier.fillMaxWidth(),
            label = { Text("Label") },
            placeholder = { Text("GitHub token for CI") },
            singleLine = true,
            enabled = editable,
            isError = errorFor(VaultProblem.LABEL_TOO_LONG) != null,
            supportingText = errorFor(VaultProblem.LABEL_TOO_LONG)?.let { { Text(it) } },
        )
        OutlinedTextField(
            value = note,
            onValueChange = { note = it },
            modifier = Modifier.fillMaxWidth(),
            label = { Text("Note") },
            minLines = 2,
            maxLines = 6,
            enabled = editable,
            isError = errorFor(VaultProblem.NOTE_TOO_LARGE) != null,
            supportingText = { Text(errorFor(VaultProblem.NOTE_TOO_LARGE) ?: "For you only. Never sent.") },
        )

        SettingsSectionHeader(title = "Offer To")
        VaultScopeSection(
            scope = scope,
            computers = computers,
            enabled = editable,
            repositoryInput = repositoryInput,
            onRepositoryInput = { repositoryInput = it },
            onChange = { scope = it },
        )
        SettingsFootnote(
            "Default destination: ${entry?.takeIf { it.scope == draft.scope }?.defaultDestination ?: draft.scope.defaultDestination}",
        )

        Spacer(Modifier.height(4.dp))
        Button(
            onClick = {
                attempted = true
                if (problems.isEmpty()) onSave(draft)
            },
            enabled = busy == null,
            modifier = Modifier.fillMaxWidth(),
        ) {
            if (saving) {
                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                Spacer(Modifier.size(8.dp))
                Text("Saving…")
            } else {
                Text(if (entry == null) "Add Secret" else "Save")
            }
        }
        if (entry != null) {
            OutlinedButton(
                onClick = { confirmDelete = true },
                enabled = busy == null,
                modifier = Modifier.fillMaxWidth(),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error),
            ) {
                Icon(Icons.Rounded.DeleteOutline, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.size(8.dp))
                Text(if (deleting) "Deleting…" else "Delete")
            }
        }
        Spacer(Modifier.height(32.dp))
    }

    if (confirmDelete && entry != null) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text("Delete ${entry.name}?") },
            text = {
                Text("This removes the secret from this phone. Copies already on computers stay; rotate it at its provider to revoke it.")
            },
            confirmButton = {
                TextButton(onClick = {
                    confirmDelete = false
                    onDelete(entry.id)
                }) { Text("Delete", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { confirmDelete = false }) { Text("Cancel") } },
        )
    }
}

/** Before the first Save, only flag what the person already typed wrong, not what is still empty. */
private fun VaultProblem.showsWhileTyping(name: String, value: String, label: String, note: String): Boolean = when (this) {
    VaultProblem.NAME_INVALID -> name.isNotEmpty()
    VaultProblem.VALUE_BLANK -> value.isNotEmpty()
    VaultProblem.NAME_TOO_LONG, VaultProblem.NAME_TAKEN, VaultProblem.VALUE_TOO_LARGE,
    VaultProblem.LABEL_TOO_LONG, VaultProblem.NOTE_TOO_LARGE, VaultProblem.TOO_MANY_ENTRIES,
    -> name.isNotEmpty() || value.isNotEmpty() || label.isNotEmpty() || note.isNotEmpty()
}
