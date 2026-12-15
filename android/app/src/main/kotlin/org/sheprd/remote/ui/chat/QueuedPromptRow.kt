package org.sheprd.remote.ui.chat

import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.SubdirectoryArrowRight
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.PauseCircle
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.sheprd.model.Queued

/**
 * A prompt waiting for the agent, drawn as the person's own prompt not yet
 * sent, as iOS `QueuedRow` does: the prompt card in a lighter tint with a
 * dashed edge, then its status and labelled buttons, large enough to hit
 * without hiding the prompt. A steered prompt is already with the agent, so
 * it shows a solid card and no buttons.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun QueuedPromptRow(
    queued: Queued, onSendNow: () -> Unit, onRemove: () -> Unit, onEdit: (() -> Unit)? = null,
    showActions: Boolean = true,
) {
    val accent = MaterialTheme.colorScheme.primary
    val shape = MaterialTheme.shapes.large
    Column(
        modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Surface(
            color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = if (queued.steered) 0.55f else 0.25f),
            shape = shape,
            modifier = Modifier
                .fillMaxWidth()
                .then(if (queued.steered) Modifier else Modifier.dashedBorder(accent.copy(alpha = 0.6f))),
        ) {
            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (queued.text.isNotEmpty()) {
                    Text(
                        text = queued.text,
                        style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                        maxLines = 5,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                val pictures = queued.attachments.size
                if (pictures > 0) {
                    QueuedLabel(
                        icon = Icons.Default.Image,
                        text = if (pictures == 1) "1 picture" else "$pictures pictures",
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
        // One line when it fits; the buttons wrap under the status otherwise.
        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            verticalArrangement = Arrangement.spacedBy(6.dp),
            itemVerticalAlignment = Alignment.CenterVertically,
        ) {
            val (status, icon) = when {
                queued.steered -> "Steering · next step" to Icons.Default.SubdirectoryArrowRight
                queued.held -> "Held" to Icons.Default.PauseCircle
                else -> "Queued" to Icons.Default.Schedule
            }
            QueuedLabel(
                icon = icon,
                text = status,
                color = if (queued.steered) accent else MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f).padding(start = 4.dp),
            )
            if (showActions && !queued.steered) {
                val compact = PaddingValues(horizontal = 12.dp, vertical = 6.dp)
                if (onEdit != null && queued.editToken != null) {
                    OutlinedButton(onClick = onEdit, contentPadding = compact) { Text("Edit") }
                }
                OutlinedButton(
                    onClick = onRemove,
                    contentPadding = compact,
                    modifier = Modifier.semantics { contentDescription = "Remove from the queue" },
                ) {
                    Icon(Icons.Default.Close, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("Remove")
                }
                FilledTonalButton(onClick = onSendNow, contentPadding = compact) {
                    Icon(Icons.Default.ArrowUpward, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    // A held prompt waits for no turn: it starts one.
                    Text(if (queued.held) "Send now" else "Steer now", fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
}

@Composable
private fun QueuedLabel(icon: ImageVector, text: String, color: androidx.compose.ui.graphics.Color, modifier: Modifier = Modifier) {
    Row(modifier = modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(14.dp))
        Text(text, style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold), color = color, maxLines = 1)
    }
}

private fun Modifier.dashedBorder(color: androidx.compose.ui.graphics.Color): Modifier = drawWithContent {
    drawContent()
    val stroke = 1.5.dp.toPx()
    val radius = 16.dp.toPx()
    drawRoundRect(
        color = color,
        topLeft = androidx.compose.ui.geometry.Offset(stroke / 2, stroke / 2),
        size = androidx.compose.ui.geometry.Size(size.width - stroke, size.height - stroke),
        cornerRadius = CornerRadius(radius),
        style = Stroke(width = stroke, pathEffect = PathEffect.dashPathEffect(floatArrayOf(5.dp.toPx(), 4.dp.toPx()))),
    )
}
