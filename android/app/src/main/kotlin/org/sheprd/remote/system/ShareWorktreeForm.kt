package org.sheprd.remote.system

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MenuAnchorType
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.io.ByteArrayOutputStream
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.sheprd.model.AgentChoice
import org.sheprd.model.Home
import org.sheprd.model.NewOptions
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.ui.design.PullRequestPill

internal enum class AndroidWorktreeMode(val prefValue: String, val label: String) {
    CREATE_NEW("new", "Create New"),
    CHOOSE_EXISTING("existing", "Choose Existing"),
    ;

    companion object {
        fun fromPref(value: String?): AndroidWorktreeMode =
            entries.firstOrNull { it.prefValue == value } ?: CREATE_NEW
    }
}

internal data class SharedImageItem(
    val id: String = UUID.randomUUID().toString(),
    val uri: Uri,
    val preview: ImageBitmap,
    val jpegBytes: ByteArray,
)

private const val MAX_RAW_IMAGE_BYTES = 16 * 1024 * 1024
private const val MAX_IMAGE_DIM = 2048

/**
 * Reads at most [maxBytes] from [stream], returning `null` if the stream
 * exceeds that limit so an untrusted intent cannot exhaust process memory.
 */
private fun readBoundedBytes(stream: java.io.InputStream, maxBytes: Int): ByteArray? {
    val out = ByteArrayOutputStream()
    val buf = ByteArray(16 * 1024)
    var total = 0
    while (true) {
        val n = stream.read(buf)
        if (n < 0) break
        total += n
        if (total > maxBytes) return null
        out.write(buf, 0, n)
    }
    return out.toByteArray()
}

/**
 * Decodes a shared content [Uri] safely with a 16 MiB input cap, header-only
 * dimension probing, and power-of-two `inSampleSize` downsampling before
 * allocating pixels, then encodes a bounded JPEG (<= 3.2 MiB, matching the
 * daemon's `MAX_UPLOAD` limit).
 */
internal suspend fun prepareSharedImage(context: Context, uri: Uri): SharedImageItem? =
    withContext(Dispatchers.IO) {
        runCatching {
            val raw = context.contentResolver.openInputStream(uri)?.use {
                readBoundedBytes(it, MAX_RAW_IMAGE_BYTES)
            } ?: return@runCatching null

            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(raw, 0, raw.size, bounds)
            val srcW = bounds.outWidth
            val srcH = bounds.outHeight
            if (srcW <= 0 || srcH <= 0) return@runCatching null

            var sampleSize = 1
            while ((srcW / sampleSize) > MAX_IMAGE_DIM || (srcH / sampleSize) > MAX_IMAGE_DIM) {
                sampleSize *= 2
            }
            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = sampleSize
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            val decoded = BitmapFactory.decodeByteArray(raw, 0, raw.size, decodeOpts)
                ?: return@runCatching null
            val scaled = if (decoded.width > MAX_IMAGE_DIM || decoded.height > MAX_IMAGE_DIM) {
                val scale = MAX_IMAGE_DIM.toFloat() / maxOf(decoded.width, decoded.height)
                val resized = Bitmap.createScaledBitmap(
                    decoded,
                    (decoded.width * scale).toInt().coerceAtLeast(1),
                    (decoded.height * scale).toInt().coerceAtLeast(1),
                    true,
                )
                if (resized !== decoded) decoded.recycle()
                resized
            } else {
                decoded
            }
            val upright = uprighted(scaled, raw)
            var quality = 88
            var jpeg: ByteArray
            do {
                val out = ByteArrayOutputStream()
                upright.compress(Bitmap.CompressFormat.JPEG, quality, out)
                jpeg = out.toByteArray()
                quality -= 12
            } while (jpeg.size > 3_200_000 && quality >= 40)
            SharedImageItem(uri = uri, preview = upright.asImageBitmap(), jpegBytes = jpeg)
        }.getOrNull()
    }

@Composable
internal fun ScreenshotPreviewStrip(
    images: List<SharedImageItem>,
    enabled: Boolean = true,
    onRemove: (String) -> Unit,
) {
    if (images.isEmpty()) return
    var previewed by remember { mutableStateOf<SharedImageItem?>(null) }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            if (images.size == 1) "1 Screenshot Attached" else "${images.size} Screenshots Attached",
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (images.size == 1) {
            val item = images.first()
            val ratio = (item.preview.width.toFloat() / item.preview.height.coerceAtLeast(1).toFloat())
                .coerceIn(0.25f, 4f)
            Box(
                modifier = Modifier.fillMaxWidth(),
                contentAlignment = Alignment.Center,
            ) {
                ScreenshotPreviewTile(
                    item = item,
                    enabled = enabled,
                    onPreview = { previewed = item },
                    onRemove = onRemove,
                    modifier = Modifier
                        .heightIn(max = 260.dp)
                        .aspectRatio(ratio),
                )
            }
        } else {
            LazyRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                items(images, key = { it.id }) { item ->
                    val ratio = (item.preview.width.toFloat() / item.preview.height.coerceAtLeast(1).toFloat())
                        .coerceIn(0.25f, 4f)
                    val maxH = 160f
                    val maxW = 260f
                    val tileH = if (ratio > maxW / maxH) maxW / ratio else maxH
                    val tileW = tileH * ratio
                    ScreenshotPreviewTile(
                        item = item,
                        enabled = enabled,
                        onPreview = { previewed = item },
                        onRemove = onRemove,
                        modifier = Modifier.size(width = tileW.dp, height = tileH.dp),
                    )
                }
            }
        }
    }

    previewed?.let { current ->
        Dialog(
            onDismissRequest = { previewed = null },
            properties = DialogProperties(usePlatformDefaultWidth = false),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = 0.94f))
                    .clickable { previewed = null },
            ) {
                Image(
                    bitmap = current.preview,
                    contentDescription = "Full-screen screenshot preview",
                    contentScale = ContentScale.Fit,
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(16.dp),
                )
                IconButton(
                    onClick = { previewed = null },
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(16.dp)
                        .clip(CircleShape)
                        .background(Color.Black.copy(alpha = 0.65f)),
                ) {
                    Icon(
                        Icons.Default.Close,
                        contentDescription = "Close preview",
                        tint = Color.White,
                    )
                }
            }
        }
    }
}

@Composable
private fun ScreenshotPreviewTile(
    item: SharedImageItem,
    enabled: Boolean,
    onPreview: () -> Unit,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier = modifier
            .clip(RoundedCornerShape(14.dp))
            .border(
                1.dp,
                MaterialTheme.colorScheme.outlineVariant,
                RoundedCornerShape(14.dp),
            )
            .clickable(enabled = enabled) { onPreview() },
    ) {
        Image(
            bitmap = item.preview,
            contentDescription = "Shared screenshot",
            contentScale = ContentScale.Fit,
            modifier = Modifier.fillMaxSize(),
        )
        Box(
            modifier = Modifier
                .align(Alignment.TopEnd)
                .padding(6.dp)
                .size(24.dp)
                .clip(CircleShape)
                .background(Color.Black.copy(alpha = 0.65f))
                .clickable(enabled = enabled) { onRemove(item.id) },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Default.Close,
                contentDescription = "Remove screenshot",
                tint = Color.White,
                modifier = Modifier.size(14.dp),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class, ExperimentalMaterial3Api::class)
@Composable
internal fun ShareWorktreeForm(
    machines: List<MachineState>,
    selectedDevice: String,
    onSelectDevice: (String) -> Unit,
    worktreeMode: AndroidWorktreeMode,
    onSelectWorktreeMode: (AndroidWorktreeMode) -> Unit,
    workspaces: List<Home.Workspace>,
    loadingWorkspaces: Boolean,
    selectedWorkspaceId: String,
    onSelectWorkspace: (String) -> Unit,
    worktreeQuery: String,
    onWorktreeQueryChange: (String) -> Unit,
    options: NewOptions?,
    loadingOptions: Boolean,
    projectPath: String,
    onProjectPathChange: (String) -> Unit,
    selectedAgentId: String,
    onSelectAgent: (String) -> Unit,
    selectedModelId: String,
    onSelectModel: (String) -> Unit,
    selectedThoughtId: String,
    onSelectThought: (String) -> Unit,
    selectedModeId: String,
    onSelectMode: (String) -> Unit,
    autoAccept: Boolean,
    onAutoAcceptChange: (Boolean) -> Unit,
    usesProvider: Boolean,
    newWorktreeOptions: @Composable () -> Unit,
    branch: String,
    onBranchChange: (String) -> Unit,
    title: String,
    onTitleChange: (String) -> Unit,
    enabled: Boolean = true,
) {
    if (machines.isEmpty()) {
        Surface(
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
            shape = RoundedCornerShape(14.dp),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                "Pair a computer in Sheprd first so its projects, providers, and models appear here.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(14.dp),
            )
        }
        return
    }

    val agents = options?.agents.orEmpty()
    val selectedAgent: AgentChoice? = agents.firstOrNull { it.id == selectedAgentId } ?: agents.firstOrNull()
    var usingCustomProject by remember(selectedDevice) { mutableStateOf(false) }

    Surface(
        tonalElevation = 1.dp,
        shape = RoundedCornerShape(16.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            // Host (Computer)
            Text("Host", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                machines.forEach { m ->
                    FilterChip(
                        selected = m.computer.device == selectedDevice,
                        enabled = enabled,
                        onClick = { onSelectDevice(m.computer.device) },
                        label = { Text(m.computer.name) },
                    )
                }
            }

            // Worktree mode: Create New vs Choose Existing
            SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                AndroidWorktreeMode.entries.forEachIndexed { idx, entry ->
                    SegmentedButton(
                        selected = worktreeMode == entry,
                        onClick = { onSelectWorktreeMode(entry) },
                        shape = SegmentedButtonDefaults.itemShape(idx, AndroidWorktreeMode.entries.size),
                        enabled = enabled,
                    ) { Text(entry.label) }
                }
            }

            if (worktreeMode == AndroidWorktreeMode.CHOOSE_EXISTING) {
                ExistingWorktreeSearchPicker(
                    workspaces = workspaces,
                    loading = loadingWorkspaces,
                    selectedWorkspaceId = selectedWorkspaceId,
                    onSelectWorkspace = onSelectWorkspace,
                    query = worktreeQuery,
                    onQueryChange = onWorktreeQueryChange,
                    enabled = enabled,
                )
            } else {
                // Project
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Project", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                    if (loadingOptions) {
                        CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                    }
                }
                val folders = options?.folders.orEmpty()
                if (folders.isNotEmpty()) {
                    var expanded by remember { mutableStateOf(false) }
                    ExposedDropdownMenuBox(
                        expanded = expanded && enabled,
                        onExpandedChange = { if (enabled) expanded = !expanded },
                    ) {
                        OutlinedTextField(
                            value = if (usingCustomProject) "Custom path…" else projectPath.substringAfterLast('/').ifEmpty { projectPath },
                            onValueChange = {},
                            readOnly = true,
                            enabled = enabled,
                            singleLine = true,
                            supportingText = if (!usingCustomProject && projectPath.isNotEmpty()) {
                                { Text(projectPath, maxLines = 1, overflow = TextOverflow.Ellipsis, fontFamily = FontFamily.Monospace) }
                            } else null,
                            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = expanded && enabled) },
                            modifier = Modifier.menuAnchor(MenuAnchorType.PrimaryNotEditable).fillMaxWidth(),
                        )
                        ExposedDropdownMenu(expanded = expanded && enabled, onDismissRequest = { expanded = false }) {
                            folders.forEach { folder ->
                                DropdownMenuItem(
                                    text = {
                                        Column {
                                            Text(folder.substringAfterLast('/').ifEmpty { folder }, fontWeight = FontWeight.Medium)
                                            Text(folder, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        }
                                    },
                                    onClick = {
                                        usingCustomProject = false
                                        onProjectPathChange(folder)
                                        expanded = false
                                    },
                                )
                            }
                            HorizontalDivider()
                            DropdownMenuItem(
                                text = { Text("Custom path…", fontWeight = FontWeight.Medium) },
                                onClick = {
                                    usingCustomProject = true
                                    expanded = false
                                },
                            )
                        }
                    }
                    if (usingCustomProject) {
                        OutlinedTextField(
                            value = projectPath,
                            onValueChange = onProjectPathChange,
                            enabled = enabled,
                            label = { Text("Repository path") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                } else {
                    OutlinedTextField(
                        value = projectPath,
                        onValueChange = onProjectPathChange,
                        enabled = enabled,
                        label = { Text("Repository path") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }

            HorizontalDivider()

            // New worktree branch and title
            if (worktreeMode == AndroidWorktreeMode.CREATE_NEW) {
                newWorktreeOptions()
                OutlinedTextField(
                    value = branch,
                    onValueChange = onBranchChange,
                    enabled = enabled,
                    label = { Text("Worktree branch") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = title,
                    onValueChange = onTitleChange,
                    enabled = enabled,
                    label = { Text("Title (optional)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (!usesProvider) return@Column

            // Provider (Agent)
            Text("Provider", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
            if (agents.isNotEmpty()) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    agents.forEach { agent ->
                        FilterChip(
                            selected = selectedAgentId == agent.id,
                            enabled = enabled,
                            onClick = { onSelectAgent(agent.id) },
                            label = { Text(agent.name) },
                        )
                    }
                }
            } else {
                OutlinedTextField(
                    value = selectedAgentId,
                    onValueChange = onSelectAgent,
                    enabled = enabled,
                    label = { Text("Agent (claude, codex, gemini…)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            // LLM (Model)
            if (selectedAgent != null && selectedAgent.models.isNotEmpty()) {
                var modelMenuExpanded by remember { mutableStateOf(false) }
                val currentModelName = selectedAgent.models.firstOrNull { it.id == selectedModelId }?.name ?: "Agent Default"
                ExposedDropdownMenuBox(
                    expanded = modelMenuExpanded && enabled,
                    onExpandedChange = { if (enabled) modelMenuExpanded = !modelMenuExpanded },
                ) {
                    OutlinedTextField(
                        value = currentModelName,
                        onValueChange = {},
                        readOnly = true,
                        enabled = enabled,
                        singleLine = true,
                        label = { Text("LLM / Model") },
                        trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = modelMenuExpanded && enabled) },
                        modifier = Modifier.menuAnchor(MenuAnchorType.PrimaryNotEditable).fillMaxWidth(),
                    )
                    ExposedDropdownMenu(expanded = modelMenuExpanded && enabled, onDismissRequest = { modelMenuExpanded = false }) {
                        DropdownMenuItem(
                            text = { Text("Agent Default") },
                            onClick = { onSelectModel(""); modelMenuExpanded = false },
                        )
                        selectedAgent.models.forEach { choice ->
                            DropdownMenuItem(
                                text = {
                                    Column {
                                        Text(choice.name)
                                        choice.description?.let { desc ->
                                            Text(desc, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        }
                                    }
                                },
                                onClick = { onSelectModel(choice.id); modelMenuExpanded = false },
                            )
                        }
                    }
                }
            }

            // Thinking / Effort level
            if (selectedAgent != null && selectedAgent.thoughtLevels.isNotEmpty()) {
                Text("Thinking", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    selectedAgent.thoughtLevels.forEach { choice ->
                        FilterChip(
                            selected = selectedThoughtId == choice.id,
                            enabled = enabled,
                            onClick = { onSelectThought(if (selectedThoughtId == choice.id) "" else choice.id) },
                            label = { Text(choice.name) },
                        )
                    }
                }
            }

            // Mode
            if (selectedAgent != null && selectedAgent.modes.isNotEmpty()) {
                Text("Mode", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    selectedAgent.modes.forEach { choice ->
                        FilterChip(
                            selected = selectedModeId == choice.id,
                            enabled = enabled,
                            onClick = { onSelectMode(if (selectedModeId == choice.id) "" else choice.id) },
                            label = { Text(choice.name) },
                        )
                    }
                }
            }

            HorizontalDivider()

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Auto-accept tool calls", style = MaterialTheme.typography.bodyMedium)
                Spacer(Modifier.width(8.dp))
                Switch(checked = autoAccept, onCheckedChange = onAutoAcceptChange, enabled = enabled)
            }
        }
    }
    Spacer(Modifier.height(4.dp))
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ExistingWorktreeSearchPicker(
    workspaces: List<Home.Workspace>,
    loading: Boolean,
    selectedWorkspaceId: String,
    onSelectWorkspace: (String) -> Unit,
    query: String,
    onQueryChange: (String) -> Unit,
    enabled: Boolean,
) {
    var sheetOpen by remember { mutableStateOf(false) }
    val selected = workspaces.firstOrNull { it.id == selectedWorkspaceId }

    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Worktree", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
            if (loading && workspaces.isEmpty()) {
                CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
            }
        }
        if (workspaces.isEmpty()) {
            Text(
                if (loading) "Loading worktrees…" else "No open worktrees found on this host yet.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = MaterialTheme.colorScheme.surface,
                modifier = Modifier
                    .fillMaxWidth()
                    .border(
                        width = 1.dp,
                        color = MaterialTheme.colorScheme.outlineVariant,
                        shape = RoundedCornerShape(12.dp),
                    )
                    .clickable(enabled = enabled) { sheetOpen = true },
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (selected != null) {
                        WorktreeRowContent(ws = selected, emphasized = true, modifier = Modifier.weight(1f))
                    } else {
                        Text(
                            "Search worktrees, branches, or PR #",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    Icon(
                        Icons.Default.ChevronRight,
                        contentDescription = "Choose worktree",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }

    if (sheetOpen) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        val filtered = remember(workspaces, query) {
            workspaces.filter { it.matchesShareQuery(query) }
        }
        ModalBottomSheet(
            onDismissRequest = { sheetOpen = false },
            sheetState = sheetState,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding()
                    .padding(horizontal = 16.dp)
                    .padding(bottom = 16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        "Choose Worktree",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        "${filtered.size} of ${workspaces.size}",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                OutlinedTextField(
                    value = query,
                    onValueChange = onQueryChange,
                    singleLine = true,
                    leadingIcon = { Icon(Icons.Default.Search, contentDescription = null) },
                    trailingIcon = if (query.isNotEmpty()) {
                        {
                            IconButton(onClick = { onQueryChange("") }) {
                                Icon(Icons.Default.Close, contentDescription = "Clear search")
                            }
                        }
                    } else null,
                    placeholder = { Text("Search worktrees, branches, or PR #") },
                    modifier = Modifier.fillMaxWidth(),
                )
                if (filtered.isEmpty()) {
                    Text(
                        "No matching worktrees or PRs.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(vertical = 16.dp),
                    )
                } else {
                    LazyColumn(
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.fillMaxWidth().heightIn(max = 420.dp),
                    ) {
                        items(filtered, key = { it.id }) { ws ->
                            val isSelected = ws.id == selectedWorkspaceId
                            Surface(
                                shape = RoundedCornerShape(12.dp),
                                tonalElevation = if (isSelected) 4.dp else 0.dp,
                                color = if (isSelected) {
                                    MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.45f)
                                } else {
                                    MaterialTheme.colorScheme.surface
                                },
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .border(
                                        width = if (isSelected) 1.5.dp else 1.dp,
                                        color = if (isSelected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
                                        shape = RoundedCornerShape(12.dp),
                                    )
                                    .clickable {
                                        onSelectWorkspace(ws.id)
                                        sheetOpen = false
                                    },
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    WorktreeRowContent(ws = ws, emphasized = isSelected, modifier = Modifier.weight(1f))
                                    if (isSelected) {
                                        Icon(
                                            Icons.Default.Check,
                                            contentDescription = "Selected",
                                            tint = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier.size(18.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun WorktreeRowContent(
    ws: Home.Workspace,
    emphasized: Boolean,
    modifier: Modifier = Modifier,
) {
    Column(modifier = modifier, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                ws.label,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = if (emphasized) FontWeight.SemiBold else FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            ws.pullRequest?.let { pr ->
                PullRequestPill(pr)
            }
        }
        val meta = listOfNotNull(
            ws.worktree?.label?.takeIf { it.isNotEmpty() },
            ws.branch?.takeIf { it.isNotEmpty() },
        ).joinToString(" · ")
        if (meta.isNotEmpty()) {
            Text(
                meta,
                style = MaterialTheme.typography.bodySmall,
                fontFamily = FontFamily.Monospace,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (ws.cwd.isNotEmpty()) {
            Text(
                ws.cwd,
                style = MaterialTheme.typography.labelSmall,
                fontFamily = FontFamily.Monospace,
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.72f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
