package org.sheprd.remote.ui.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.sheprd.model.AgentRoute
import org.sheprd.model.PaneKey
import org.sheprd.model.Transcript
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.net.MoveReply
import org.sheprd.remote.net.MoveRequest
import org.sheprd.remote.net.moveChat
import org.sheprd.remote.ui.design.BannerCard
import org.sheprd.remote.ui.design.SettingsChoiceRow
import org.sheprd.remote.ui.design.SettingsExpressiveGroup
import org.sheprd.remote.ui.design.SettingsFootnote
import org.sheprd.remote.ui.design.SettingsSectionHeader
import org.sheprd.remote.ui.design.settingsPositionFor

@Composable
internal fun MoveNotice(show: () -> Unit) {
    BannerCard(
        Icons.Default.Lock, MaterialTheme.colorScheme.primary, "Read-only chat",
        "Check the move or open the conversation on its new computer.",
        modifier = Modifier.padding(16.dp), actionLabel = "View move", onAction = show,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ContinueChatSheet(
    fleet: FleetController,
    key: PaneKey,
    transcript: Transcript,
    sending: Boolean,
    close: () -> Unit,
    open: (AgentRoute) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val state by fleet.state.collectAsState()
    val targets = state.machines.filter { it.computer.device != key.device }
    val blocked = sending || transcript.answering || transcript.permissions.isNotEmpty() || transcript.queued.isNotEmpty()
    var reply by remember(key) { mutableStateOf<MoveReply?>(null) }
    var busy by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var choice by remember { mutableStateOf(0) }
    var target by remember { mutableStateOf<String?>(null) }
    var confirm by remember { mutableStateOf(false) }
    val targetName = targets.firstOrNull { it.computer.device == target }?.computer?.name ?: "another computer"

    fun run(label: String, preview: Boolean = false, work: suspend () -> MoveReply) {
        if (busy != null) return
        busy = label
        error = null
        scope.launch {
            try {
                val result = work()
                reply = if (result.review != null && !preview) MoveReply("available") else result
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                error = "Couldn’t check the move. Reconnect both computers and check their Sheprd versions."
            } finally {
                busy = null
            }
        }
    }

    fun origin(action: String, clone: Boolean? = null) {
        val req = MoveRequest(action, key.pane, job = reply?.job, choice = choice, clone = clone)
        run(if (action == "cancel") "Requesting cancellation…" else "Checking move…") {
            fleet.moveChat(key.device, req)
        }
    }

    LaunchedEffect(key) { origin("status") }
    LaunchedEffect(reply?.running, error, busy) {
        while (reply?.running == true && error == null && busy == null) {
            delay(1000)
            try {
                reply = fleet.moveChat(key.device, MoveRequest("status", key.pane))
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                error = "Connection lost. Check status before trying again."
            }
        }
    }
    ModalBottomSheet(onDismissRequest = close) {
        Column(
            modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text("Continue on another computer", style = MaterialTheme.typography.titleLarge)
            val move = reply
            val review = move?.review
            when {
                busy != null -> {
                    Text(busy.orEmpty())
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
                error != null -> {
                    Text(error.orEmpty())
                    TextButton(onClick = { origin("status") }) { Text("Check status") }
                }
                move == null -> Text("Checking chat…")
                move.phase == "done" -> {
                    Text("This chat is read-only. Original files and history remain here.")
                    Button(onClick = {
                        run("Finding destination…") {
                            val found = targets.firstOrNull { m ->
                                m.status == MachineLinkState.ONLINE && try {
                                    fleet.moveChat(m.computer.device, MoveRequest("identity")).member == move.target
                                } catch (e: CancellationException) {
                                    throw e
                                } catch (_: Exception) { false }
                            }
                            val located = if (found != null && move.job != null && move.target != null) {
                                fleet.moveChat(found.computer.device, MoveRequest("locate", job = move.job))
                            } else null
                            if (found != null && located?.destination != null && located.member == move.target) {
                                close()
                                open(AgentRoute.Chat(PaneKey(found.computer.device, located.destination), found.computer.name))
                            } else error = "Reconnect the destination and make sure the moved chat is open there."
                            move
                        }
                    }) { Text("Open chat on $targetName") }
                }
                move.running -> {
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                    Text(move.progress)
                    SettingsFootnote("Keep both computers awake. Reopen Session to check progress.")
                    if (move.canCancel) TextButton(onClick = { confirm = true }) { Text("Cancel move") }
                }
                move.phase == "uncertain" || move.phase == "interrupted" -> {
                    val decided = move.phase == "uncertain"
                    move.error?.let { Text(it) }
                    Text(if (decided) "Activation is unconfirmed. This chat stays locked." else "The move stopped before activation.")
                    Button(onClick = { origin("recover") }) { Text(if (decided) "Check activation" else "Release original chat") }
                }
                review != null -> {
                    val git = review.snapshot
                    SettingsSectionHeader("Destination · $targetName")
                    Text(git.origin)
                    SettingsFootnote("${git.branch} · ${git.head.take(8)}")
                    SettingsExpressiveGroup {
                        review.places.forEachIndexed { i, place ->
                            SettingsChoiceRow(
                                if (place.clone) "Clone into ${place.repository}" else place.repository,
                                if (place.clone || git.branch == place.branch) "New worktree · ${place.branch}" else "Branch in use · Create ${place.branch}",
                                choice == i, settingsPositionFor(i, review.places.size), { choice = i },
                            )
                        }
                    }
                    TextButton(onClick = { target = null; reply = MoveReply("available") }) { Text("Choose another computer") }
                    SettingsSectionHeader("Moving · ${review.bytes} of 50,000,000 bytes")
                    MoveDetails("Unpushed commits", git.commits)
                    MoveDetails("Staged", git.staged)
                    MoveDetails("Unstaged", git.unstaged)
                    MoveDetails("New files", git.newFiles)
                    MoveDetails("Messages out of ${review.total}", review.messages)
                    SettingsSectionHeader("Staying here")
                    SettingsFootnote("Ignored files, credentials, older messages, attachments, tool logs and other chats. Check for sensitive text. Detection can miss secrets.")
                    Text("${review.agent} starts fresh with this context and waits for your next message. This chat becomes read-only. Your files stay here.")
                    if (blocked) Text("Finish pending sends and approvals first.")
                    review.places.getOrNull(choice)?.let { place ->
                        if (place.clone) SettingsFootnote("Uses the destination’s Git credentials. Clone traffic is separate.")
                        Button(onClick = { origin("start", place.clone) }, enabled = !blocked && target != null) {
                            Text(if (place.clone) "Clone and move to $targetName" else "Move to $targetName")
                        }
                    }
                }
                else -> {
                    move.error?.let { Text(it) }
                    if (move.phase == "cancelled") Text("Move canceled")
                    SettingsSectionHeader("Paired computers")
                    if (blocked) Text("Finish the current turn, approvals and pending sends first.")
                    if (targets.isEmpty()) Text("Pair another computer in Settings first.")
                    targets.forEach { machine ->
                        val dest = machine.computer
                        val reason = when (machine.status) {
                            MachineLinkState.ONLINE -> null
                            MachineLinkState.OUTDATED -> "Update Sheprd"
                            MachineLinkState.CONNECTING -> "Connecting"
                            MachineLinkState.REVOKED -> "Pairing revoked"
                            MachineLinkState.OFFLINE -> "Offline"
                        }
                        TextButton(enabled = !blocked && reason == null, onClick = {
                            target = dest.device
                            choice = 0
                            run("Checking fleet access…", preview = true) {
                                val source = fleet.moveChat(key.device, MoveRequest("identity"))
                                if (source.member == null) return@run source
                                val grant = fleet.moveChat(dest.device, MoveRequest("grant", source = source.member))
                                if (grant.job == null || grant.member == null) return@run grant
                                busy = "Checking repository and local changes…"
                                fleet.moveChat(key.device, MoveRequest("preview", key.pane, target = grant.member, job = grant.job))
                            }
                        }) { Text("${dest.name} · ${reason ?: "Review"}") }
                    }
                    SettingsFootnote("Both computers need fleet access. Choosing one checks the project without sending your changes.")
                }
            }
        }
    }
    if (confirm) {
        AlertDialog(
            onDismissRequest = { confirm = false }, title = { Text("Cancel this move?") },
            confirmButton = { TextButton(onClick = { confirm = false; origin("cancel") }) { Text("Cancel move") } },
            dismissButton = { TextButton(onClick = { confirm = false }) { Text("Keep moving") } },
        )
    }
}

@Composable
private fun MoveDetails(title: String, items: List<String>) {
    var open by remember(items) { mutableStateOf(false) }
    TextButton(enabled = items.isNotEmpty(), onClick = { open = !open }) {
        Text("${items.size} · $title")
    }
    if (open) items.forEach { Text(it, style = MaterialTheme.typography.bodyMedium) }
}
