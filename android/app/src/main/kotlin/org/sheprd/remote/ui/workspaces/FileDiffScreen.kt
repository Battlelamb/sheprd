package org.sheprd.remote.ui.workspaces

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.sheprd.model.ChangeScope
import org.sheprd.model.DiffLine
import org.sheprd.model.FileDiff
import org.sheprd.model.WorkspaceKey
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.ui.theme.SheprdColors

/**
 * One changed file's diff, pushed over Changes so Back returns to the file list.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FileDiffScreen(
    fleet: FleetController,
    key: WorkspaceKey,
    path: String,
    scope: ChangeScope,
    onBack: () -> Unit,
    onOpenFiles: (org.sheprd.remote.ui.DetailRoute.Files) -> Unit,
) {
    var fileDiff by remember(key, path, scope) { mutableStateOf<FileDiff?>(null) }
    var selected by remember(key, path, scope) { mutableStateOf<DiffLine?>(null) }
    var diffLoading by remember(key, path, scope) { mutableStateOf(true) }

    LaunchedEffect(key, path, scope) {
        diffLoading = true
        fileDiff = fleet.loadFileDiff(key.device, key.workspace, path, scope).getOrNull()
        diffLoading = false
    }
    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            title = { Text(path.substringAfterLast('/'), maxLines = 1, overflow = TextOverflow.Ellipsis) },
            navigationIcon = {
                IconButton(onClick = onBack) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back to files")
                }
            },
        )
        if (diffLoading) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        } else {
            val diff = fileDiff
            val lines = diff?.lines.orEmpty()
            val note = diff?.note
            val target = selected ?: lines.firstOrNull { it.new != null }
            if (target != null) DiffFilesEntry(fleet, key, path, target, onOpenFiles)
            LazyColumn(
                modifier = Modifier.fillMaxSize().background(SheprdColors.TerminalBackground).horizontalScroll(rememberScrollState()),
                contentPadding = PaddingValues(12.dp),
            ) {
                if (note != null) {
                    item {
                        Text(
                            text = note,
                            color = Color(0xFF8B949E),
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(bottom = 8.dp),
                        )
                    }
                }
                items(lines) { line ->
                    val bg = when (line.kind) {
                        DiffLine.Kind.ADDED -> Color(0xFF133A23)
                        DiffLine.Kind.REMOVED -> Color(0xFF44181E)
                        DiffLine.Kind.HUNK -> Color(0xFF1A2A42)
                        DiffLine.Kind.CONTEXT, DiffLine.Kind.META -> Color.Transparent
                    }
                    val fg = when (line.kind) {
                        DiffLine.Kind.ADDED -> Color(0xFF7EE787)
                        DiffLine.Kind.REMOVED -> Color(0xFFFF7B72)
                        DiffLine.Kind.HUNK -> Color(0xFF79C0FF)
                        DiffLine.Kind.META -> Color(0xFF8B949E)
                        DiffLine.Kind.CONTEXT -> SheprdColors.TerminalForeground
                    }
                    val numPrefix = when (line.kind) {
                        DiffLine.Kind.HUNK, DiffLine.Kind.META -> ""
                        else -> {
                            val oldCol = line.old?.toString()?.padStart(4) ?: "    "
                            val newCol = line.new?.toString()?.padStart(4) ?: "    "
                            "$oldCol $newCol "
                        }
                    }
                    val rendered = "$numPrefix${line.mark}${line.text}"
                    Text(
                        text = rendered.ifEmpty { " " },
                        color = fg,
                        fontFamily = FontFamily.Monospace,
                        fontSize = 12.sp,
                        modifier = Modifier.fillMaxWidth().background(bg).clickable(enabled = line.new != null, onClickLabel = "Select source line") { selected = line }.padding(horizontal = 4.dp, vertical = 1.dp),
                    )
                }
            }
        }
    }
}
