package org.sheprd.remote.ui.design

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.launch
import org.sheprd.model.ChatItem
import org.sheprd.model.Home
import org.sheprd.model.Permission
import org.sheprd.model.PermissionKind
import org.sheprd.model.PermissionOption
import org.sheprd.model.RowText
import org.sheprd.remote.system.BiometricGuard
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.ui.components.MachineStatusBadge
import org.sheprd.remote.ui.components.rememberRowMarkdown
import org.sheprd.remote.ui.theme.SheprdColors

/**
 * The needs-you card: a question or permission answered in place, on Home and
 * in a chat. Radius lg, a red rail and a red border at `Tokens.Opacity.tintBorder`;
 * "Allow once" is the red prominent action and the rest are secondary.
 * "Always" answers ask for biometrics first.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AnswerCard(
    item: ChatItem,
    question: Permission,
    activity: FragmentActivity?,
    onOpenChat: () -> Unit,
    onAnswer: suspend (PermissionOption) -> String?,
    onAnswerQuestion: suspend (List<String>) -> String? = { "This question cannot be answered here." },
    showsComputer: Boolean = true,
    offline: Boolean = false,
    fileFleet: org.sheprd.remote.data.FleetController? = null,
    onManageLabels: (() -> Unit)? = null,
    onFilterLabel: ((String) -> Unit)? = null,
) {
    val fileToken = question.question?.fileToken
    val file = remember(item.key, question.id, fileToken) { QuestionFileState() }
    val scope = rememberCoroutineScope()
    var menuOpen by remember(item.key, question.id, fileToken) { mutableStateOf(false) }
    var sending by remember(item.key, question.id, fileToken) { mutableStateOf(false) }
    var problem by remember(item.key, question.id, fileToken) { mutableStateOf<String?>(null) }
    var chosenOptions by remember(item.key, question.id, fileToken) { mutableStateOf<Set<String>>(emptySet()) }
    var customAnswer by remember(item.key, question.id, fileToken) { mutableStateOf("") }
    val placeParts = RowText.placeParts(
        computerName = item.computer.name,
        workspace = item.workspace,
        showsWorkspace = true,
        showsComputer = showsComputer,
    )

    Card(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(Tokens.Radius.lg),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.30f)),
        border = BorderStroke(1.dp, SheprdColors.StatusBlocked.copy(alpha = Tokens.Opacity.tintBorder)),
    ) {
        Box(modifier = Modifier.fillMaxWidth()) {
            Box(
                modifier = Modifier
                    .matchParentSize()
                    .padding(start = 6.dp, top = 12.dp, bottom = 12.dp),
            ) {
                Box(
                    modifier = Modifier
                        .align(Alignment.CenterStart)
                        .width(Tokens.Size.statusRail)
                        .fillMaxHeight()
                        .clip(RoundedCornerShape(50))
                        .background(SheprdColors.StatusBlocked),
                )
            }
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 16.dp, end = 14.dp, top = 12.dp, bottom = 12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(
                    modifier = Modifier.fillMaxWidth().combinedClickable(
                        onClick = onOpenChat,
                        onLongClickLabel = "Manage labels",
                        onLongClick = onManageLabels?.let { { menuOpen = true } },
                    ),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = rememberRowMarkdown(RowText.title(item)),
                            style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            text = Home.AgentStatus.BLOCKED.label,
                            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                            color = Tokens.StatusInk.blocked.current,
                            maxLines = 1,
                        )
                    }
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s)) {
                        PlaceText(parts = placeParts, modifier = Modifier.weight(1f, fill = false))
                        if (offline) MachineStatusBadge(MachineLinkState.OFFLINE)
                    }
                    if (onManageLabels != null) {
                        DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                            ManageLabelsItem { menuOpen = false; onManageLabels() }
                        }
                    }
                }

            val tags = item.workspace.rowLabels(item.chat.labels)
            if (tags.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    AgentTags(tags, onFilterLabel, onManageLabels)
                }
            }

            val asked = question.question
            if (asked != null) {
                asked.header?.takeIf { it.isNotBlank() }?.let { hdr ->
                    Text(hdr, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                }
                Text(
                    text = asked.text.ifBlank { question.title },
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    modifier = Modifier.clickable(onClick = onOpenChat),
                )
                if (asked.options.isNotEmpty()) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        asked.options.forEach { opt ->
                            val selected = opt.label in chosenOptions
                            FilterChip(
                                selected = selected,
                                enabled = !sending && !file.busy && !file.locked,
                                onClick = {
                                    // Never attach a custom response to a fixed choice.
                                    file.clear()
                                    if (!asked.multiple) customAnswer = ""
                                    chosenOptions = if (asked.multiple) {
                                        if (selected) chosenOptions - opt.label else chosenOptions + opt.label
                                    } else {
                                        if (selected) emptySet() else setOf(opt.label)
                                    }
                                },
                                label = {
                                    Column {
                                        Text(opt.label, maxLines = 2)
                                        opt.description?.takeIf { it.isNotBlank() }?.let { desc ->
                                            Text(desc, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2)
                                        }
                                    }
                                },
                            )
                        }
                    }
                }
                OutlinedTextField(
                    value = customAnswer,
                    onValueChange = {
                        customAnswer = it
                        if (!asked.multiple && it.isNotBlank()) chosenOptions = emptySet()
                    },
                    enabled = !sending && !file.locked,
                    label = { Text(if (asked.options.isEmpty()) "Your answer" else "Or type your own answer") },
                    singleLine = false,
                    maxLines = 3,
                    modifier = Modifier.fillMaxWidth(),
                )
                if (fileToken != null && fileFleet != null) {
                    androidx.compose.runtime.key(item.key, question.id, fileToken) {
                        QuestionFilePicker(file, item, question.id, fileToken, fileFleet, sending) {
                            chosenOptions = emptySet()
                        }
                    }
                }
                val readyAnswers = asked.answers(chosenOptions, customAnswer)
                Button(
                    enabled = !sending && !file.busy && !file.locked &&
                        (if (file.selected) file.upload != null else readyAnswers.isNotEmpty()),
                    onClick = {
                        sending = true
                        problem = null
                        scope.launch {
                            problem = if (file.selected && fileFleet != null && fileToken != null) {
                                file.answer(fileFleet, item, question.id, fileToken, customAnswer)
                            } else onAnswerQuestion(readyAnswers)
                            sending = false
                        }
                    },
                    colors = ButtonDefaults.buttonColors(containerColor = SheprdColors.StatusBlocked, contentColor = Color.White),
                ) {
                    Text(if (sending) "Sending…" else "Send Answer")
                }
            } else {
                Text(
                    text = question.title,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    modifier = Modifier.clickable(onClick = onOpenChat),
                )

                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    question.options.forEach { opt ->
                        val onClickOpt = {
                            if (!sending) {
                                sending = true
                                problem = null
                                scope.launch {
                                    val needsAuth = opt.kind == PermissionKind.ALLOW_ALWAYS || opt.kind == PermissionKind.REJECT_ALWAYS
                                    val allowed = if (needsAuth) {
                                        if (activity == null) {
                                            problem = "Device authentication is required for permanent approvals."
                                            false
                                        } else {
                                            val unavailable = BiometricGuard.availabilityMessage(activity)
                                            if (unavailable != null) {
                                                problem = unavailable
                                                false
                                            } else {
                                                BiometricGuard.confirm(
                                                    activity = activity,
                                                    title = if (opt.kind == PermissionKind.ALLOW_ALWAYS) "Always allow?" else "Always deny?",
                                                    subtitle = "Confirm to apply \"${opt.name}\" for \"${question.title}\".",
                                                )
                                            }
                                        }
                                    } else true
                                    if (allowed) {
                                        problem = onAnswer(opt)
                                    }
                                    sending = false
                                }
                            }
                        }
                        if (opt.kind == PermissionKind.ALLOW_ONCE) {
                            Button(
                                onClick = onClickOpt,
                                enabled = !sending,
                                colors = ButtonDefaults.buttonColors(containerColor = SheprdColors.StatusBlocked, contentColor = Color.White),
                            ) { Text(opt.name, maxLines = 1) }
                        } else {
                            FilledTonalButton(onClick = onClickOpt, enabled = !sending) {
                                Text(opt.name, maxLines = 1)
                            }
                        }
                    }
                }
            }
            if (problem != null) {
                Text(problem!!, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            }
            }
        }
    }
}
