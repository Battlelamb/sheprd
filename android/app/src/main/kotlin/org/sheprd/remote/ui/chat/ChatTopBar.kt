package org.sheprd.remote.ui.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import org.sheprd.model.Home
import org.sheprd.remote.ui.design.Tokens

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
    belowBar: @Composable () -> Unit = {},
    actions: @Composable RowScope.() -> Unit,
) {
    Column(modifier = modifier.fillMaxWidth()) {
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
            actions = actions,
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
