package org.sheprd.remote.ui.terminal

import androidx.compose.foundation.layout.Box
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import kotlinx.coroutines.launch
import org.sheprd.model.Home
import org.sheprd.model.PaneKey
import org.sheprd.model.TermAction
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.ui.theme.SheprdColors

/** The terminal's header: back, the tab's name, paste, things to send, and the Sheprd actions. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TerminalTopBar(
    fleet: FleetController,
    key: PaneKey,
    title: String,
    terminal: Home.TerminalRow?,
    showBack: Boolean,
    uploading: Boolean,
    onBack: () -> Unit,
    onPaste: () -> Unit,
    onWrite: (String, (Boolean) -> Unit) -> Unit,
    onPhoto: () -> Unit,
    onFile: () -> Unit,
    onOpenConvertedChat: (PaneKey, String) -> Unit,
    onProblem: (String?) -> Unit,
) {
    val scope = rememberCoroutineScope()
    var showPlusMenu by remember { mutableStateOf(false) }
    var showActionsMenu by remember { mutableStateOf(false) }
    var writing by remember { mutableStateOf(false) }
    // What Write Text holds, kept when it is cancelled or fails to arrive.
    var draft by rememberSaveable(key) { mutableStateOf("") }

    fun run(action: TermAction, leaves: Boolean = false) {
        showActionsMenu = false
        scope.launch {
            fleet.sendTermAction(key, action)
            if (leaves) onBack()
        }
    }

    TopAppBar(
        colors = TopAppBarDefaults.topAppBarColors(
            containerColor = SheprdColors.TerminalSurface,
            titleContentColor = SheprdColors.TerminalForeground,
            navigationIconContentColor = SheprdColors.TerminalForeground,
            actionIconContentColor = SheprdColors.TerminalForeground,
        ),
        title = { Text(title, maxLines = 1) },
        navigationIcon = {
            if (showBack) {
                IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back") }
            }
        },
        actions = {
            IconButton(onClick = onPaste) { Icon(Icons.Default.ContentPaste, contentDescription = "Paste") }
            Box {
                IconButton(onClick = { showPlusMenu = true }, enabled = !uploading) {
                    Icon(Icons.Default.Add, contentDescription = "Send text, a picture, or a file")
                }
                DropdownMenu(expanded = showPlusMenu, onDismissRequest = { showPlusMenu = false }) {
                    DropdownMenuItem(text = { Text("Write Text…") }, onClick = { showPlusMenu = false; writing = true })
                    DropdownMenuItem(text = { Text("Photo Library") }, onClick = { showPlusMenu = false; onPhoto() })
                    DropdownMenuItem(text = { Text("Choose File…") }, onClick = { showPlusMenu = false; onFile() })
                }
            }
            Box {
                IconButton(onClick = { showActionsMenu = true }) {
                    Icon(Icons.Default.MoreVert, contentDescription = "Sheprd actions")
                }
                DropdownMenu(expanded = showActionsMenu, onDismissRequest = { showActionsMenu = false }) {
                    if (terminal?.offers("split") != false) {
                        DropdownMenuItem(text = { Text("Split Right") }, onClick = { run(TermAction.SPLIT_RIGHT) })
                        DropdownMenuItem(text = { Text("Split Down") }, onClick = { run(TermAction.SPLIT_DOWN) })
                    }
                    if (terminal?.offers("zoom") != false) {
                        DropdownMenuItem(text = { Text(if (terminal?.zoomed == true) "Unzoom" else "Zoom") }, onClick = { run(TermAction.ZOOM) })
                    }
                    terminal?.convert?.let { offer ->
                        DropdownMenuItem(text = { Text("Move Agent into Chat") }, onClick = {
                            showActionsMenu = false
                            scope.launch {
                                fleet.convertTerminalToChat(key.device, offer)
                                    .onSuccess { newPane ->
                                        if (newPane != null) {
                                            onOpenConvertedChat(PaneKey(key.device, newPane), offer.agent)
                                        } else {
                                            onProblem("The chat is still starting; it shows in your list once it is up.")
                                        }
                                    }
                                    .onFailure { onProblem(it.message) }
                            }
                        })
                    }
                    DropdownMenuItem(
                        text = { Text("Close Pane", color = SheprdColors.StatusBlocked) },
                        onClick = { run(TermAction.CLOSE_PANE, leaves = true) },
                    )
                }
            }
        },
    )

    if (writing) {
        AlertDialog(
            onDismissRequest = { writing = false },
            title = { Text("Paste Text to Terminal") },
            text = {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    minLines = 3,
                    maxLines = 8,
                    placeholder = { Text("Multi-line text or command…") },
                )
            },
            confirmButton = {
                TextButton(
                    enabled = draft.isNotEmpty(),
                    onClick = {
                        val text = draft
                        writing = false
                        // Kept until it arrives, so nothing written is lost to a dropped link.
                        onWrite(text) { arrived -> if (arrived && draft == text) draft = "" }
                    },
                ) { Text("Send") }
            },
            dismissButton = { TextButton(onClick = { writing = false }) { Text("Cancel") } },
        )
    }
}
