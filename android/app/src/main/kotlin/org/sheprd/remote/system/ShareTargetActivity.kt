package org.sheprd.remote.system

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Fingerprint
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import org.sheprd.github.GitHubTextSanitizer
import org.sheprd.model.NewSources
import org.sheprd.model.RecentWorkspace
import org.sheprd.model.WorktreeBackend
import org.sheprd.remote.ui.workspaces.BackendSegments
import org.sheprd.remote.ui.workspaces.WorkspaceMenu
import org.sheprd.model.ChatStart
import org.sheprd.model.Home
import org.sheprd.model.NewChatRequest
import org.sheprd.model.NewOptions
import org.sheprd.model.NewWorkspaceRequest
import org.sheprd.remote.SheprdApp
import org.sheprd.remote.ui.theme.SheprdTheme

private enum class AndroidShareMode(val label: String) {
    WORKTREE("Worktree"),
    EXISTING_CHAT("Existing Chat"),
}

/**
 * WhatsApp-style Android Share Sheet target (`ACTION_SEND` / `ACTION_SEND_MULTIPLE`):
 * displays attached screenshot previews prominently, lets the user pick Host,
 * Project, Provider (ACP agent), LLM (model), Thinking level, Mode, Branch, and
 * write a prompt to spin up a new worktree + ACP chat — or send into an existing chat.
 */
class ShareTargetActivity : FragmentActivity() {
    @OptIn(ExperimentalMaterial3Api::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val app = SheprdApp.from(this)
        val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT).orEmpty()
        val initialUris = extractImageUris(intent).distinct().take(4)
        val prefs = getSharedPreferences("sheprd_share_picks", Context.MODE_PRIVATE)

        setContent {
            val settings by app.fleet.settings.collectAsState()
            val fleetState by app.fleet.state.collectAsState()
            val scope = rememberCoroutineScope()

            // The person's picks are saved, so a rotation keeps them.
            var mode by rememberSaveable { mutableStateOf(AndroidShareMode.WORKTREE) }
            var worktreeMode by rememberSaveable { mutableStateOf(AndroidWorktreeMode.fromPref(prefs.getString("worktreeMode", null))) }
            var prompt by rememberSaveable { mutableStateOf(sharedText) }
            var images by remember { mutableStateOf<List<SharedImageItem>>(emptyList()) }
            var imagesLoaded by remember(initialUris) { mutableStateOf(initialUris.isEmpty()) }
            var loadingImages by remember(initialUris) { mutableStateOf(initialUris.isNotEmpty()) }
            var selectedDevice by rememberSaveable { mutableStateOf(prefs.getString("device", "").orEmpty()) }
            var optionsByDevice by remember { mutableStateOf<Map<String, NewOptions>>(emptyMap()) }
            var workspacesByDevice by remember { mutableStateOf<Map<String, List<Home.Workspace>>>(emptyMap()) }
            val options = optionsByDevice[selectedDevice]
            var loadingOptions by remember { mutableStateOf(false) }
            var loadingWorkspaces by remember { mutableStateOf(false) }
            var projectPath by rememberSaveable { mutableStateOf(prefs.getString("project", "").orEmpty()) }
            var selectedWorkspaceId by rememberSaveable { mutableStateOf(prefs.getString("workspace", "").orEmpty()) }
            var worktreeQuery by rememberSaveable { mutableStateOf("") }
            var selectedAgent by rememberSaveable { mutableStateOf(prefs.getString("agent", "claude").orEmpty().ifEmpty { "claude" }) }
            var selectedModel by rememberSaveable { mutableStateOf(prefs.getString("model", "").orEmpty()) }
            var selectedThought by rememberSaveable { mutableStateOf(prefs.getString("thought", "").orEmpty()) }
            var selectedMode by rememberSaveable { mutableStateOf(prefs.getString("mode", "").orEmpty()) }
            var userPickedModel by rememberSaveable { mutableStateOf(false) }
            var userPickedThought by rememberSaveable { mutableStateOf(false) }
            var userPickedMode by rememberSaveable { mutableStateOf(false) }
            var autoAccept by rememberSaveable { mutableStateOf(prefs.getBoolean("autoAccept", false)) }
            val proposal = rememberSaveable { NewWorkspaceRequest.proposedBranch() }
            var editedBranch by rememberSaveable { mutableStateOf<String?>(null) }
            var title by rememberSaveable { mutableStateOf("") }
            val slug = GitHubTextSanitizer.slug(title)
            val branch = editedBranch ?: if (slug.isEmpty()) proposal else "worktree/$slug"
            var recent by remember { mutableStateOf(app.fleet.recentWorkspace()) }
            var preference by rememberSaveable { mutableStateOf<String?>(null) }
            val preferred = preference ?: recent?.workspace?.backend
            val backend = options?.backend(preferred)
            val terminals = options?.shareTerminals(backend, loadingImages || images.isNotEmpty()).orEmpty()
            var selectedTerminal by rememberSaveable { mutableStateOf<String?>(null) }
            val terminal = selectedTerminal?.takeIf { it in terminals }
            val createNew = mode == AndroidShareMode.WORKTREE && worktreeMode == AndroidWorktreeMode.CREATE_NEW
            val usesProvider = !createNew || (backend != WorktreeBackend.T3 && terminal == null)
            var bases by remember(selectedDevice, projectPath) { mutableStateOf(emptyList<NewSources.Base>()) }
            var baseName by rememberSaveable(selectedDevice, projectPath) { mutableStateOf<String?>(null) }
            val base = bases.firstOrNull { it.name == baseName } ?: bases.firstOrNull()
            var selectedChatId by rememberSaveable { mutableStateOf("") }

            var sending by remember { mutableStateOf(false) }
            var statusMessage by remember { mutableStateOf<String?>(null) }
            var error by remember { mutableStateOf<String?>(null) }
            var unlocked by remember(settings.requireBiometricLock) { mutableStateOf(!settings.requireBiometricLock) }
            var lockMessage by remember { mutableStateOf<String?>(null) }
            val lifecycleOwner = LocalLifecycleOwner.current

            LaunchedEffect(unlocked, createNew, selectedDevice, projectPath, options) {
                if (!unlocked || !createNew || backend == null || projectPath.isBlank() || bases.isNotEmpty()) {
                    return@LaunchedEffect
                }
                if (projectPath !in options?.folders.orEmpty()) delay(350)
                val read = app.fleet.newSources(selectedDevice, projectPath.trim())
                ensureActive()
                bases = read?.bases.orEmpty()
            }

            LaunchedEffect(initialUris, unlocked) {
                if (!unlocked || imagesLoaded) return@LaunchedEffect
                loadingImages = true
                var failedCount = 0
                val loaded = mutableListOf<SharedImageItem>()
                for (uri in initialUris) {
                    val prepared = prepareSharedImage(this@ShareTargetActivity, uri)
                    if (prepared != null) loaded.add(prepared) else failedCount += 1
                }
                images = loaded
                if (failedCount > 0) {
                    error = if (failedCount == 1) {
                        "1 shared image could not be loaded (unsupported or over 16 MiB)."
                    } else {
                        "$failedCount shared images could not be loaded (unsupported or over 16 MiB)."
                    }
                }
                imagesLoaded = true
                loadingImages = false
            }

            LaunchedEffect(fleetState.machines) {
                if (selectedDevice.isEmpty() || fleetState.machines.none { it.computer.device == selectedDevice }) {
                    selectedDevice = fleetState.machines.firstOrNull()?.computer?.device.orEmpty()
                }
            }

            val selectedMachine = fleetState.machines.firstOrNull { it.computer.device == selectedDevice }
            LaunchedEffect(selectedDevice, selectedMachine?.home) {
                val live = selectedMachine?.home ?: return@LaunchedEffect
                if (selectedDevice.isEmpty()) return@LaunchedEffect
                workspacesByDevice = workspacesByDevice + (selectedDevice to live.workspaces)
                if (selectedWorkspaceId.isEmpty() || live.workspaces.none { it.id == selectedWorkspaceId }) {
                    selectedWorkspaceId = live.workspaces.firstOrNull()?.id.orEmpty()
                }
            }

            LaunchedEffect(fleetState.chatItems) {
                if (selectedChatId.isEmpty() || fleetState.chatItems.none { it.id == selectedChatId }) {
                    selectedChatId = fleetState.chatItems.firstOrNull()?.id.orEmpty()
                }
            }

            LaunchedEffect(selectedDevice, unlocked) {
                if (!unlocked || selectedDevice.isEmpty()) return@LaunchedEffect
                val targetDevice = selectedDevice
                loadingOptions = true
                loadingWorkspaces = true
                error = null
                coroutineScope {
                    launch {
                        app.fleet.newOptions(targetDevice).onSuccess { loaded ->
                            optionsByDevice = optionsByDevice + (targetDevice to loaded)
                            if (selectedDevice != targetDevice) return@onSuccess
                            if (projectPath.isEmpty() || projectPath !in loaded.folders) {
                                projectPath = loaded.recent.firstOrNull() ?: loaded.folders.firstOrNull().orEmpty()
                            }
                            val agent = loaded.agent(selectedAgent)
                            if (agent != null) {
                                selectedAgent = agent.id
                                if (!userPickedModel && agent.models.none { it.id == selectedModel }) {
                                    selectedModel = agent.defaultModel ?: agent.models.firstOrNull()?.id.orEmpty()
                                } else if (selectedModel.isNotEmpty() && agent.models.none { it.id == selectedModel }) {
                                    selectedModel = ""
                                }
                                if (!userPickedThought && agent.thoughtLevels.none { it.id == selectedThought }) {
                                    selectedThought = agent.defaultThought ?: agent.thoughtLevels.firstOrNull()?.id.orEmpty()
                                } else if (selectedThought.isNotEmpty() && agent.thoughtLevels.none { it.id == selectedThought }) {
                                    selectedThought = ""
                                }
                                if (!userPickedMode && agent.modes.none { it.id == selectedMode }) {
                                    selectedMode = agent.defaultMode ?: agent.modes.firstOrNull()?.id.orEmpty()
                                } else if (selectedMode.isNotEmpty() && agent.modes.none { it.id == selectedMode }) {
                                    selectedMode = ""
                                }
                            }
                        }.onFailure { err ->
                            if (selectedDevice == targetDevice && optionsByDevice[targetDevice] == null && worktreeMode == AndroidWorktreeMode.CREATE_NEW) {
                                error = err.message
                            }
                        }
                        if (selectedDevice == targetDevice) {
                            loadingOptions = false
                        }
                    }
                    launch {
                        val initialLiveHome = app.fleet.state.value.machines
                            .firstOrNull { it.computer.device == targetDevice }
                            ?.home
                        app.fleet.fetchHome(targetDevice).onSuccess { home ->
                            recent = RecentWorkspace.latest(recent, listOf(targetDevice to home))
                            val currentLiveHome = app.fleet.state.value.machines
                                .firstOrNull { it.computer.device == targetDevice }
                                ?.home
                            // Do not clobber a newer live home snapshot that arrived while fetchHome was in flight.
                            if (currentLiveHome == initialLiveHome) {
                                workspacesByDevice = workspacesByDevice + (targetDevice to home.workspaces)
                                if (selectedDevice == targetDevice && (selectedWorkspaceId.isEmpty() || home.workspaces.none { it.id == selectedWorkspaceId })) {
                                    selectedWorkspaceId = home.workspaces.firstOrNull()?.id.orEmpty()
                                }
                            }
                        }.onFailure { err ->
                            val hasFallback = app.fleet.state.value.machines
                                .firstOrNull { it.computer.device == targetDevice }
                                ?.home
                                ?.workspaces
                                ?.isNotEmpty() == true
                            if (selectedDevice == targetDevice && workspacesByDevice[targetDevice].isNullOrEmpty() && !hasFallback && worktreeMode == AndroidWorktreeMode.CHOOSE_EXISTING) {
                                error = err.message
                            }
                        }
                        if (selectedDevice == targetDevice) {
                            loadingWorkspaces = false
                        }
                    }
                }
            }

            LaunchedEffect(settings.requireBiometricLock) {
                if (settings.requireBiometricLock) {
                    window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
                } else {
                    window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
                }
            }

            DisposableEffect(lifecycleOwner, settings.requireBiometricLock) {
                val observer = LifecycleEventObserver { _, event ->
                    if (event == Lifecycle.Event.ON_STOP && settings.requireBiometricLock) {
                        unlocked = false
                    }
                }
                lifecycleOwner.lifecycle.addObserver(observer)
                onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
            }

            SheprdTheme(appearance = settings.appearance, dynamicColor = settings.dynamicColor) {
                if (settings.requireBiometricLock && !unlocked) {
                    LaunchedEffect(settings.requireBiometricLock, unlocked) {
                        val unavailable = BiometricGuard.availabilityMessage(this@ShareTargetActivity)
                        if (unavailable != null) {
                            lockMessage = unavailable
                        } else {
                            lockMessage = null
                            unlocked = BiometricGuard.confirm(
                                activity = this@ShareTargetActivity,
                                title = "Unlock Sheprd",
                                subtitle = "Verify your identity before sharing to Sheprd.",
                            )
                        }
                    }
                    Surface(modifier = Modifier.fillMaxSize()) {
                        Column(
                            modifier = Modifier.fillMaxSize().padding(32.dp),
                            verticalArrangement = Arrangement.Center,
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Icon(Icons.Default.Fingerprint, contentDescription = null, modifier = Modifier.size(64.dp), tint = MaterialTheme.colorScheme.primary)
                            Spacer(Modifier.height(16.dp))
                            Text("Sheprd is locked", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
                            lockMessage?.let { msg ->
                                Spacer(Modifier.height(8.dp))
                                Text(msg, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error, textAlign = TextAlign.Center)
                            }
                            Spacer(Modifier.height(16.dp))
                            Button(onClick = {
                                scope.launch {
                                    val unavailable = BiometricGuard.availabilityMessage(this@ShareTargetActivity)
                                    if (unavailable != null) {
                                        lockMessage = unavailable
                                    } else {
                                        lockMessage = null
                                        unlocked = BiometricGuard.confirm(
                                            activity = this@ShareTargetActivity,
                                            title = "Unlock Sheprd",
                                            subtitle = "Verify your identity before sharing to Sheprd.",
                                        )
                                    }
                                }
                            }) { Text("Unlock") }
                        }
                    }
                    return@SheprdTheme
                }

                val hasContent = prompt.isNotBlank() || images.isNotEmpty()
                val hostWorkspaces = workspacesByDevice[selectedDevice] ?: selectedMachine?.home?.workspaces.orEmpty()
                val effectiveWorkspaceId = if (hostWorkspaces.any { it.id == selectedWorkspaceId }) {
                    selectedWorkspaceId
                } else {
                    hostWorkspaces.firstOrNull()?.id.orEmpty()
                }
                val selectedChat = fleetState.chatItems.firstOrNull { it.id == selectedChatId }
                val canSend = !sending && !loadingImages && hasContent && when (mode) {
                    AndroidShareMode.WORKTREE -> selectedDevice.isNotEmpty() && (!usesProvider || selectedAgent.isNotBlank()) && when (worktreeMode) {
                        AndroidWorktreeMode.CREATE_NEW -> options != null && projectPath.isNotBlank() && NewWorkspaceRequest.plausibleBranch(branch)
                        AndroidWorktreeMode.CHOOSE_EXISTING -> effectiveWorkspaceId.isNotEmpty()
                    }
                    AndroidShareMode.EXISTING_CHAT -> selectedChat != null
                }

                Scaffold(
                    topBar = {
                        TopAppBar(
                            title = { Text("Send to Sheprd") },
                            navigationIcon = {
                                IconButton(onClick = { finish() }, enabled = !sending) {
                                    Icon(Icons.Default.Close, contentDescription = "Close")
                                }
                            },
                        )
                    },
                    bottomBar = {
                        Surface(
                            tonalElevation = 3.dp,
                            modifier = Modifier.fillMaxWidth().navigationBarsPadding().imePadding(),
                        ) {
                            Column {
                                HorizontalDivider()
                                if (sending && statusMessage != null) {
                                    Row(
                                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp)
                                        Text(statusMessage!!, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                }
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.Bottom,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    OutlinedTextField(
                                        value = prompt,
                                        onValueChange = { prompt = it },
                                        placeholder = { Text("What should the agent fix?") },
                                        shape = RoundedCornerShape(22.dp),
                                        minLines = 1,
                                        maxLines = 4,
                                        enabled = !sending,
                                        modifier = Modifier.weight(1f),
                                    )
                                    FilledIconButton(
                                        enabled = canSend,
                                        shape = CircleShape,
                                        modifier = Modifier.size(48.dp),
                                        onClick = {
                                            if (settings.requireBiometricLock && !unlocked) return@FilledIconButton
                                            sending = true
                                            error = null
                                            prefs.edit()
                                                .putString("device", selectedDevice)
                                                .putString("worktreeMode", worktreeMode.prefValue)
                                                .putString("workspace", effectiveWorkspaceId)
                                                .putString("project", projectPath)
                                                .putString("agent", selectedAgent)
                                                .putString("model", selectedModel)
                                                .putString("thought", selectedThought)
                                                .putString("mode", selectedMode)
                                                .putBoolean("autoAccept", autoAccept)
                                                .apply()
                                            scope.launch {
                                                val jpegs = images.map { it.jpegBytes }
                                                when (mode) {
                                                    AndroidShareMode.WORKTREE -> {
                                                        val agentInfo = options?.agents?.firstOrNull { it.id == selectedAgent }
                                                        val start = ChatStart(
                                                            mode = selectedMode.ifEmpty { null },
                                                            option = agentInfo?.modeOption,
                                                            autoAccept = autoAccept,
                                                            model = selectedModel.ifEmpty { null },
                                                            modelOption = agentInfo?.modelOption,
                                                            thoughtLevel = selectedThought.ifEmpty { null },
                                                            thoughtOption = agentInfo?.thoughtOption,
                                                        ).takeIf { it.mode != null || it.autoAccept || it.model != null || it.thoughtLevel != null }
                                                        when (worktreeMode) {
                                                            AndroidWorktreeMode.CREATE_NEW -> {
                                                                statusMessage = if (jpegs.isEmpty()) "Starting worktree & agent…" else "Uploading screenshots & starting agent…"
                                                                val req = NewWorkspaceRequest(
                                                                    cwd = projectPath.trim(),
                                                                    branch = branch.trim(),
                                                                    agent = selectedAgent.trim().ifBlank { "codex" },
                                                                    prompt = prompt.trim(),
                                                                    start = start.takeIf { usesProvider },
                                                                    backend = backend?.wire,
                                                                    base = base?.commit,
                                                                    opens = if (terminal != null) "shell" else null,
                                                                    terminal = terminal,
                                                                    title = title.trim().ifEmpty { null },
                                                                )
                                                                val device = selectedDevice
                                                                app.fleet.startWorktreeFromShare(
                                                                    device,
                                                                    req,
                                                                    jpegs,
                                                                    onMade = {
                                                                        app.fleet.rememberWorkspace(RecentWorkspace.fromRequest(
                                                                            device, req, selectedMachine?.home,
                                                                            RecentWorkspace.START_NEW_BRANCH, preferred,
                                                                        ))
                                                                    },
                                                                    onStep = { step ->
                                                                        statusMessage = when (step) {
                                                                            "fetching" -> "Fetching branch…"
                                                                            "checking_out" -> "Creating Git worktree…"
                                                                            "opening" -> "Opening workspace…"
                                                                            "starting_chat" -> "Starting agent & sending prompt…"
                                                                            "done" -> "Sent to agent"
                                                                            else -> "Working…"
                                                                        }
                                                                    },
                                                                )
                                                                    .onSuccess { finish() }
                                                                    .onFailure {
                                                                        error = it.message ?: "Failed to start worktree"
                                                                        statusMessage = null
                                                                        sending = false
                                                                    }
                                                            }
                                                            AndroidWorktreeMode.CHOOSE_EXISTING -> {
                                                                statusMessage = if (jpegs.isEmpty()) "Starting agent in worktree…" else "Uploading screenshots & starting agent…"
                                                                val req = NewChatRequest(
                                                                    agent = selectedAgent.trim(),
                                                                    prompt = prompt.trim(),
                                                                    start = start,
                                                                )
                                                                app.fleet.startChatInWorktreeFromShare(
                                                                    selectedDevice,
                                                                    effectiveWorkspaceId,
                                                                    req,
                                                                    jpegs,
                                                                )
                                                                    .onSuccess { finish() }
                                                                    .onFailure {
                                                                        error = it.message ?: "Failed to start agent in worktree"
                                                                        statusMessage = null
                                                                        sending = false
                                                                    }
                                                            }
                                                        }
                                                    }
                                                    AndroidShareMode.EXISTING_CHAT -> {
                                                        val targetChat = selectedChat ?: return@launch
                                                        statusMessage = "Sending to chat…"
                                                        val err = app.fleet.uploadAndPrompt(targetChat.key, prompt.trim(), jpegs)
                                                        if (err == null) finish()
                                                        else {
                                                            error = err
                                                            statusMessage = null
                                                            sending = false
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                    ) {
                                        if (sending) {
                                            CircularProgressIndicator(modifier = Modifier.size(20.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                                        } else {
                                            Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Send")
                                        }
                                    }
                                }
                            }
                        }
                    },
                ) { padding ->
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(padding)
                            .verticalScroll(rememberScrollState())
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        if (loadingImages) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                                Text(
                                    "Preparing shared screenshots…",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                        ScreenshotPreviewStrip(
                            images = images,
                            enabled = !sending,
                            onRemove = { id -> images = images.filterNot { it.id == id } },
                        )

                        SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                            AndroidShareMode.entries.forEachIndexed { idx, entry ->
                                SegmentedButton(
                                    selected = mode == entry,
                                    onClick = { mode = entry },
                                    shape = SegmentedButtonDefaults.itemShape(idx, AndroidShareMode.entries.size),
                                    enabled = !sending,
                                ) { Text(entry.label) }
                            }
                        }

                        if (error != null) {
                            Text(error!!, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                        }

                        when (mode) {
                            AndroidShareMode.WORKTREE -> {
                                ShareWorktreeForm(
                                    machines = fleetState.machines,
                                    selectedDevice = selectedDevice,
                                    onSelectDevice = { device ->
                                        if (device != selectedDevice) {
                                            selectedDevice = device
                                            worktreeQuery = ""
                                            val cached = optionsByDevice[device]
                                            projectPath = cached?.recent?.firstOrNull() ?: cached?.folders?.firstOrNull().orEmpty()
                                            val nextWs = fleetState.machines
                                                .firstOrNull { it.computer.device == device }
                                                ?.home?.workspaces?.firstOrNull()?.id.orEmpty()
                                            selectedWorkspaceId = nextWs
                                        }
                                    },
                                    worktreeMode = worktreeMode,
                                    onSelectWorktreeMode = { worktreeMode = it },
                                    workspaces = hostWorkspaces,
                                    loadingWorkspaces = loadingWorkspaces,
                                    selectedWorkspaceId = effectiveWorkspaceId,
                                    onSelectWorkspace = { selectedWorkspaceId = it },
                                    worktreeQuery = worktreeQuery,
                                    onWorktreeQueryChange = { worktreeQuery = it },
                                    options = options,
                                    loadingOptions = loadingOptions,
                                    projectPath = projectPath,
                                    onProjectPathChange = { projectPath = it },
                                    selectedAgentId = selectedAgent,
                                    onSelectAgent = { id ->
                                        selectedAgent = id
                                        userPickedModel = false
                                        userPickedThought = false
                                        userPickedMode = false
                                        val info = options?.agents?.firstOrNull { it.id == id }
                                        selectedModel = info?.defaultModel ?: info?.models?.firstOrNull()?.id.orEmpty()
                                        selectedThought = info?.defaultThought ?: info?.thoughtLevels?.firstOrNull()?.id.orEmpty()
                                        selectedMode = info?.defaultMode ?: info?.modes?.firstOrNull()?.id.orEmpty()
                                    },
                                    selectedModelId = selectedModel,
                                    onSelectModel = {
                                        selectedModel = it
                                        userPickedModel = true
                                    },
                                    selectedThoughtId = selectedThought,
                                    onSelectThought = {
                                        selectedThought = it
                                        userPickedThought = true
                                    },
                                    selectedModeId = selectedMode,
                                    onSelectMode = {
                                        selectedMode = it
                                        userPickedMode = true
                                    },
                                    autoAccept = autoAccept,
                                    onAutoAcceptChange = { autoAccept = it },
                                    usesProvider = usesProvider,
                                    newWorktreeOptions = {
                                        if (backend != null) {
                                            BackendSegments(options?.offeredBackends.orEmpty(), backend, !sending) {
                                                preference = it.wire
                                            }
                                            if (terminals.isNotEmpty()) {
                                                val label: (String?) -> String = { id ->
                                                    if (id == null) "Chat" else "Terminal · $id"
                                                }
                                                WorkspaceMenu("Open in", label(terminal), listOf(null) + terminals,
                                                    !sending, label) {
                                                    preference = backend.wire
                                                    selectedTerminal = it
                                                }
                                            }
                                        } else if (options != null) {
                                            Text("Update Sheprd on this computer to choose a backend.",
                                                style = MaterialTheme.typography.bodySmall)
                                        }
                                        if (base != null) {
                                            WorkspaceMenu("Base", base.label, bases, !sending, { it.label }) { baseName = it.name }
                                        }
                                    },
                                    branch = branch,
                                    onBranchChange = { editedBranch = NewWorkspaceRequest.branchText(it) },
                                    title = title,
                                    onTitleChange = { title = it },
                                    enabled = !sending,
                                )
                            }
                            AndroidShareMode.EXISTING_CHAT -> {
                                if (fleetState.chatItems.isEmpty()) {
                                    Text(
                                        "No active chats available. Switch to New Worktree to start a fresh agent.",
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                } else {
                                    Surface(tonalElevation = 1.dp, shape = RoundedCornerShape(16.dp)) {
                                        Column {
                                            fleetState.chatItems.forEach { item ->
                                                val chosen = item.id == selectedChatId
                                                ListItem(
                                                    headlineContent = {
                                                        Text(
                                                            item.chat.title.ifBlank { item.chat.agent ?: "Chat" },
                                                            fontWeight = if (chosen) FontWeight.Bold else FontWeight.Normal,
                                                        )
                                                    },
                                                    supportingContent = { Text("${item.computer.name} · ${item.workspace.label}") },
                                                    trailingContent = if (chosen) {
                                                        { Text("Selected", color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.labelMedium) }
                                                    } else null,
                                                    modifier = Modifier.clickable(enabled = !sending) { selectedChatId = item.id },
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Spacer(Modifier.height(12.dp))
                    }
                }
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun extractImageUris(intent: Intent): List<Uri> = when (intent.action) {
        Intent.ACTION_SEND -> {
            val uri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                intent.getParcelableExtra(Intent.EXTRA_STREAM)
            }
            listOfNotNull(uri)
        }
        Intent.ACTION_SEND_MULTIPLE -> {
            val list = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
            }
            list.orEmpty()
        }
        else -> emptyList()
    }
}
