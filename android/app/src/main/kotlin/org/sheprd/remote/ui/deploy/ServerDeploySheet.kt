package org.sheprd.remote.ui.deploy

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.launch
import org.sheprd.remote.SheprdApp
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.vault.VaultBiometric
import org.sheprd.remote.vault.VaultPhase
import org.sheprd.deploy.CodingAgentChoice
import org.sheprd.deploy.DigitalOceanConstants
import org.sheprd.deploy.DropletSummary
import org.sheprd.remote.deploy.ServerDeployController
import org.sheprd.remote.deploy.ServerDeployUiState
import org.sheprd.remote.ui.account.SheetSystemBars
import org.sheprd.remote.ui.design.ButtonRole
import org.sheprd.remote.ui.design.IconCircleButton
import org.sheprd.remote.ui.design.SheprdButton
import org.sheprd.remote.ui.design.Tokens

/** The sheet's form, and the pages its rows open. */
internal enum class DeployPage(val title: String) {
    FORM("Deploy a server"),
    SIZE("Size"),
    REGION("Region"),
    DETAILS("Name and domain"),
    AGENTS("Coding agents"),
    TOKEN("API token"),
}

/** What the sheet can ask for, so its pages draw from state alone. */
internal interface ServerDeployActions {
    fun signIn()
    fun cancelSignIn()
    fun updateToken(value: String)
    fun saveToken()
    fun openTokensPage()
    fun refresh()
    fun signOut()
    fun selectSize(slug: String)
    fun selectRegion(slug: String)
    fun updateServerName(value: String)
    fun updateCustomDomain(value: String)
    fun toggleAddRelay(enabled: Boolean)
    fun toggleAgent(agent: CodingAgentChoice)
    fun toggleSecret(id: String, checked: Boolean) {}
    fun retryDelivery() {}
    fun clearDelivery() {}
    fun deploy()
    fun cancelDeploy()
    fun destroy(droplet: DropletSummary)
    fun openWorkspaces()
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ServerDeploySheet(
    controller: ServerDeployController,
    onDismiss: () -> Unit,
    onOpenWorkspaces: () -> Unit = onDismiss,
) {
    val ui by controller.ui.collectAsState()
    val context = LocalContext.current
    var page by rememberSaveable { mutableStateOf(DeployPage.FORM) }
    var confirmingDestroy by remember { mutableStateOf<DropletSummary?>(null) }

    val app = SheprdApp.from(context)
    val vault by app.vault.state.collectAsState()
    val fleet by app.fleet.state.collectAsState()
    val batch = ui.secrets
    val machine = fleet.machines.firstOrNull { it.computer.device == batch.device && it.computer.fingerprint.hex == batch.pin }
    val online = machine?.status == MachineLinkState.ONLINE
    val ready = vault.phase == VaultPhase.Ready
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val activity = context as? FragmentActivity
    val options = remember(vault.file, ready, batch.ids) {
        if (!ready) emptyMap() else vault.file.entries.filter { it.deployable || it.id in batch.ids }.associate { it.id to it.name }
    }
    val shown = ui.copy(secrets = batch.copy(
        options = options, online = online && ready && activity != null, computer = machine?.computer?.name ?: batch.device,
    ))
    LaunchedEffect(batch.device, batch.attempt, online, ready, lifecycle, activity) {
        if (activity != null && online && ready) {
            lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                controller.deliverSecrets(VaultBiometric.authorizer(activity))
            }
        }
    }
    LaunchedEffect(Unit) {
        app.vault.load()
        controller.loadSavedTokenIfNeeded()
    }
    // A saved token is done with its page.
    LaunchedEffect(ui.tokenSaved) {
        if (ui.tokenSaved && page == DeployPage.TOKEN) page = DeployPage.FORM
    }

    val actions = remember(controller, context, onOpenWorkspaces) {
        ControllerActions(controller, context, onOpenWorkspaces, onDestroy = { confirmingDestroy = it })
    }
    // Hiding a running deploy shows where it continues: its card in Workspaces.
    val hide = if (ui.isDeploying) onOpenWorkspaces else onDismiss
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    fun close() {
        scope.launch { sheet.hide() }.invokeOnCompletion { hide() }
    }
    ModalBottomSheet(
        onDismissRequest = hide,
        sheetState = sheet,
        // Keep the drag handle as well as the header clear of the camera cutout.
        modifier = Modifier.windowInsetsPadding(
            WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal),
        ),
        // The sheet reads this only as it opens, so it can't follow the page: Back is handled below.
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        SheetSystemBars()
        // Back leaves a page before it leaves the sheet.
        BackHandler {
            if (page != DeployPage.FORM) page = DeployPage.FORM else close()
        }
        ServerDeployContent(shown, page, actions, onPage = { page = it }, onClose = ::close)
    }

    confirmingDestroy?.let { droplet ->
        AlertDialog(
            onDismissRequest = { confirmingDestroy = null },
            title = { Text("Destroy ${droplet.name}?") },
            text = {
                Text("Permanently destroys ${droplet.sizeSlug} in ${droplet.region} on DigitalOcean and stops hourly billing immediately.")
            },
            confirmButton = {
                SheprdButton(
                    "Destroy ${droplet.name}",
                    onClick = {
                        confirmingDestroy = null
                        controller.destroyDroplet(droplet)
                    },
                    role = ButtonRole.DESTRUCTIVE,
                )
            },
            dismissButton = {
                SheprdButton("Cancel", onClick = { confirmingDestroy = null }, role = ButtonRole.QUIET)
            },
        )
    }
}

/** The sheet's inside, at full height so moving between pages never resizes it. */
@Composable
internal fun ServerDeployContent(
    ui: ServerDeployUiState,
    page: DeployPage,
    actions: ServerDeployActions,
    onPage: (DeployPage) -> Unit,
    onClose: () -> Unit,
) {
    AnimatedContent(
        targetState = page,
        transitionSpec = {
            val side = if (targetState == DeployPage.FORM) -1 else 1
            (slideInHorizontally(tween(Tokens.Motion.pushMillis)) { side * it / 6 } + fadeIn(tween(Tokens.Motion.pushMillis)))
                .togetherWith(slideOutHorizontally(tween(Tokens.Motion.pushMillis)) { -side * it / 6 } + fadeOut(tween(Tokens.Motion.pushMillis / 2)))
        },
        label = "deploy_page",
        modifier = Modifier.fillMaxSize(),
    ) { shown ->
        Column(Modifier.fillMaxSize()) {
            val back = { onPage(DeployPage.FORM) }
            if (shown == DeployPage.FORM) {
                FormHeader(hides = ui.isDeploying, onClose = onClose)
            } else {
                PageHeader(shown.title, onBack = back)
            }
            when (shown) {
                DeployPage.FORM -> {
                    DeployForm(ui, actions, onPage, Modifier.weight(1f))
                    DeployActionBar(ui, actions, onUseToken = { onPage(DeployPage.TOKEN) })
                }
                DeployPage.SIZE -> SizePage(ui, onSelect = { actions.selectSize(it); back() })
                DeployPage.REGION -> RegionPage(ui, onSelect = { actions.selectRegion(it); back() })
                DeployPage.DETAILS -> DetailsPage(ui, actions)
                DeployPage.AGENTS -> AgentsPage(ui, actions)
                DeployPage.TOKEN -> TokenPage(ui, actions)
            }
        }
    }
}

@Composable
private fun FormHeader(hides: Boolean, onClose: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = Tokens.Space.xxl, end = Tokens.Space.m, bottom = Tokens.Space.l),
        verticalAlignment = Alignment.Top,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs)) {
            Text(
                DeployPage.FORM.title,
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                "Sheprd and a private relay on DigitalOcean, ready in about 2 minutes.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        IconCircleButton(Icons.Rounded.Close, if (hides) "Hide" else "Close", onClick = onClose)
    }
}

@Composable
private fun PageHeader(title: String, onBack: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = Tokens.Space.m).padding(bottom = Tokens.Space.xs),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
    ) {
        IconCircleButton(Icons.AutoMirrored.Rounded.ArrowBack, "Back", onClick = onBack)
        Text(
            title,
            style = MaterialTheme.typography.titleLarge,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.semantics { heading() },
        )
    }
}

private class ControllerActions(
    private val controller: ServerDeployController,
    private val context: Context,
    private val onOpenWorkspaces: () -> Unit,
    private val onDestroy: (DropletSummary) -> Unit,
) : ServerDeployActions {
    override fun signIn() = controller.signInWithDigitalOcean(context)
    override fun cancelSignIn() = controller.cancelSignIn()
    override fun updateToken(value: String) = controller.updateToken(value)
    override fun saveToken() = controller.saveTokenAndRefresh()
    override fun openTokensPage() {
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(DigitalOceanConstants.TOKENS_URL))) }
    }
    override fun refresh() = controller.refreshCatalog()
    override fun signOut() = controller.forgetToken()
    override fun selectSize(slug: String) = controller.selectSize(slug)
    override fun selectRegion(slug: String) = controller.selectRegion(slug)
    override fun updateServerName(value: String) = controller.updateServerName(value)
    override fun updateCustomDomain(value: String) = controller.updateCustomDomain(value)
    override fun toggleAddRelay(enabled: Boolean) = controller.toggleAddRelay(enabled)
    override fun toggleAgent(agent: CodingAgentChoice) = controller.toggleAgent(agent)
    override fun toggleSecret(id: String, checked: Boolean) = controller.toggleSecret(id, checked)
    override fun retryDelivery() = controller.retryDelivery()
    override fun clearDelivery() = controller.clearDelivery()
    override fun deploy() = controller.deploy()
    override fun cancelDeploy() = controller.cancelDeploy()
    override fun destroy(droplet: DropletSummary) = onDestroy(droplet)
    override fun openWorkspaces() = onOpenWorkspaces()
}
