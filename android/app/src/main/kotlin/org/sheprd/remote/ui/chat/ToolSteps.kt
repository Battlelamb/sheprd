package org.sheprd.remote.ui.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.sheprd.model.Tool
import org.sheprd.model.ToolContent
import org.sheprd.model.ToolStatus
import org.sheprd.remote.ui.theme.SheprdColors

@Composable
internal fun ToolStepsCard(tools: List<Tool>) {
    var toolsExpanded by remember { mutableStateOf(false) }

    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        modifier = Modifier.fillMaxWidth().clickable { toolsExpanded = !toolsExpanded },
    ) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Default.Build, contentDescription = null, modifier = Modifier.size(16.dp), tint = MaterialTheme.colorScheme.primary)
                Text(
                    if (tools.size == 1) tools.first().title else "${tools.size} tool steps · ${tools.last().title}",
                    style = MaterialTheme.typography.labelLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Icon(if (toolsExpanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore, contentDescription = null)
            }
            if (toolsExpanded) {
                HorizontalDivider()
                tools.forEach { ToolStepDetail(it) }
            }
        }
    }
}

@Composable
internal fun ToolStepDetail(tool: Tool) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            val statusColor = when (tool.status) {
                ToolStatus.COMPLETED -> SheprdColors.StatusDone
                ToolStatus.FAILED -> SheprdColors.StatusBlocked
                else -> SheprdColors.StatusWorking
            }
            Text("●", color = statusColor)
            Text(tool.title, style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
        }
        tool.content.forEach { content ->
            when (content) {
                is ToolContent.Text -> Text(
                    content.text.take(400),
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                is ToolContent.Diff -> Text(
                    "diff: ${content.path}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.primary,
                )
                else -> {}
            }
        }
    }
}
