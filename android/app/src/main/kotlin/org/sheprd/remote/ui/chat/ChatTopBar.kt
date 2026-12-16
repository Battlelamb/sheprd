package org.sheprd.remote.ui.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.sheprd.model.Home
import org.sheprd.remote.ui.design.Tokens

/**
 * A toolbar action that renders inline when the bar has room and folds into the overflow menu
 * on narrow widths so the workspace link keeps enough space for a readable label.
 */
internal data class ChatBarAction(
    val label: String,
    val menuIcon: @Composable () -> Unit,
    val toolbarButton: @Composable () -> Unit,
    val onClick: () -> Unit,
)

/** Minimum width kept for the workspace link (folder icon, padding, and readable label). */
private val MIN_WORKSPACE_PILL_WIDTH = 108.dp

/**
 * Matches iOS: the workspace link lives in the top bar next to Back, and the chat's title ribbon
 * sits directly below it (expanding the prompt panel for prompt-titled chats, or opening session
 * settings for named chats).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ChatTopBar(
    title: String,
    promptOpen: Boolean?,
    onTogglePrompt: () -> Unit,
    answering: Boolean,
    running: Int,
    workspace: Home.Workspace?,
    onOpenWorkspace: (Home.Workspace) -> Unit,
    onBack: (() -> Unit)?,
    modifier: Modifier = Modifier,
    subtitle: String = "",
    showTitleRibbon: Boolean = true,
    onOpenSession: (() -> Unit)? = null,
    isFavorite: Boolean = false,
    onToggleFavorite: (() -> Unit)? = null,
    overflowActions: List<ChatBarAction> = emptyList(),
    pinnedActionCount: Int = 0,
    belowBar: @Composable () -> Unit = {},
    actions: @Composable RowScope.() -> Unit,
) {
    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val reservedStart = if (onBack != null) 56.dp else 16.dp
        val maxActionSlots = if (workspace == null) {
            Int.MAX_VALUE
        } else {
            ((maxWidth - reservedStart - MIN_WORKSPACE_PILL_WIDTH) / Tokens.Size.tapTargetAndroid)
                .toInt()
                .coerceAtLeast(1)
        }
        val availableForOverflow = (maxActionSlots - pinnedActionCount).coerceAtLeast(0)
        val (foldedActions, inlineActions) = if (overflowActions.size <= availableForOverflow) {
            emptyList<ChatBarAction>() to overflowActions
        } else {
            // Reserve one slot for the More button; keep the trailing higher-priority items inline.
            val inlineCount = (availableForOverflow - 1).coerceAtLeast(0)
            val split = overflowActions.size - inlineCount
            overflowActions.subList(0, split) to overflowActions.subList(split, overflowActions.size)
        }
        var overflowOpen by remember { mutableStateOf(false) }
        LaunchedEffect(foldedActions.isEmpty()) {
            if (foldedActions.isEmpty()) overflowOpen = false
        }

        Column(modifier = Modifier.fillMaxWidth()) {
            TopAppBar(
                title = {
                    if (workspace != null) {
                        Row(
                            modifier = Modifier
                                .clip(RoundedCornerShape(Tokens.Radius.sm))
                                .clickable(role = Role.Button, onClickLabel = "Open workspace") { onOpenWorkspace(workspace) }
                                .heightIn(min = Tokens.Size.tapTargetAndroid)
                                .padding(horizontal = Tokens.Space.s)
                                .testTag("chat-workspace-pill"),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(Tokens.Space.s),
                        ) {
                            Icon(
                                Icons.Rounded.Folder,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(Tokens.Icon.md),
                            )
                            Text(
                                workspace.label,
                                style = MaterialTheme.typography.titleMedium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                        }
                    }
                },
                navigationIcon = {
                    if (onBack != null) {
                        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back") }
                    }
                },
                actions = {
                    if (foldedActions.isNotEmpty()) {
                        Box {
                            IconButton(
                                onClick = { overflowOpen = true },
                                modifier = Modifier.testTag("chat-bar-more"),
                            ) {
                                Icon(Icons.Default.MoreVert, contentDescription = "More actions")
                            }
                            DropdownMenu(
                                expanded = overflowOpen,
                                onDismissRequest = { overflowOpen = false },
                            ) {
                                foldedActions.forEach { action ->
                                    DropdownMenuItem(
                                        text = { Text(action.label) },
                                        leadingIcon = action.menuIcon,
                                        onClick = {
                                            overflowOpen = false
                                            action.onClick()
                                        },
                                    )
                                }
                            }
                        }
                    }
                    inlineActions.forEach { it.toolbarButton() }
                    actions()
                },
            )
            belowBar()
            AnimatedVisibility(
                visible = showTitleRibbon || promptOpen == true,
                enter = expandVertically() + fadeIn(),
                exit = shrinkVertically() + fadeOut(),
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = Tokens.Space.xl)
                        .padding(bottom = Tokens.Space.s),
                    contentAlignment = Alignment.Center,
                ) {
                    if (promptOpen != null) {
                        PromptTitle(
                            title = title,
                            open = promptOpen,
                            onToggle = onTogglePrompt,
                            subtitle = subtitle,
                            answering = answering,
                            running = running,
                        )
                    } else {
                        ChatTitleRibbon(
                            title = title,
                            subtitle = subtitle,
                            answering = answering,
                            running = running,
                            onOpenSession = onOpenSession,
                            isFavorite = isFavorite,
                            onToggleFavorite = onToggleFavorite,
                        )
                    }
                }
            }
        }
    }
}
