package org.sheprd.remote.ui

import android.app.Activity
import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import java.time.LocalDate
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.sheprd.model.Home
import org.sheprd.model.PaneKey
import org.sheprd.remote.SheprdApp
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.FleetUiState
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.system.StoreReview

/** Home stands still this long before Google Play's prompt may cover it. */
private const val SETTLE_MS = 900L

/** How a chat stood when the person left it, for [org.sheprd.model.ReviewPrompt]. */
internal enum class ChatLeft { FINISHED, LOST, OTHER }

internal fun FleetUiState.chatLeft(key: PaneKey): ChatLeft {
    val machine = machines.firstOrNull { it.computer.device == key.device } ?: return ChatLeft.OTHER
    when (machine.presentedStatus) {
        MachineLinkState.OFFLINE -> return ChatLeft.LOST
        MachineLinkState.ONLINE -> Unit
        else -> return ChatLeft.OTHER
    }
    val chat = chatItems.firstOrNull { it.key == key }
    val finished = if (chat != null) {
        !chat.needsYou && !chat.working && chat.chat.status.finished
    } else {
        // An agent in a terminal, opened as a chat.
        terminalItems.firstOrNull { it.computer.device == key.device && it.agent?.pane == key.pane }
            ?.agent?.status?.finished == true
    }
    return if (finished) ChatLeft.FINISHED else ChatLeft.OTHER
}

private val Home.AgentStatus.finished: Boolean
    get() = this == Home.AgentStatus.DONE || this == Home.AgentStatus.IDLE

/** The chats open in [before] and no longer in [after]. */
internal fun closedChats(before: List<DetailEntry>, after: List<DetailEntry>): List<PaneKey> {
    fun chats(entries: List<DetailEntry>) = entries.mapNotNull { (it.route as? DetailRoute.Chat)?.key }
    return chats(before) - chats(after).toSet()
}

/** Each time a computer that was online goes offline; reconnecting does not undo it. */
internal fun Flow<MachineLinkState?>.losses(): Flow<Unit> = flow {
    var online = false
    collect { status ->
        when (status) {
            MachineLinkState.ONLINE -> online = true
            MachineLinkState.OFFLINE -> {
                if (online) emit(Unit)
                online = false
            }
            else -> Unit
        }
    }
}

/** Nothing is open over Home. */
internal val RootNavigation.restsOnHome: Boolean
    get() = tab == RootTab.HOME && entries.isEmpty() && !showPair && !showDeployServer && !showSshInstall && !showVoice &&
        !showAccount && newWorkspaceTarget == null && newProjectDevice == null

/**
 * Asks Google Play for its rating prompt when someone who uses Sheprd often comes
 * back to Home from a finished chat with nothing waiting on them (`ReviewPrompt`).
 * It draws nothing, and [covered] holds it back while a note is on screen.
 */
@Composable
internal fun ReviewAsker(fleet: FleetController, activity: Activity?, nav: RootNavigation, covered: Boolean) {
    if (!StoreReview.AVAILABLE) return
    val context = LocalContext.current.applicationContext
    val repository = SheprdApp.from(context).repository
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val state by fleet.state.collectAsState()
    val isCovered by rememberUpdatedState(covered)
    var opened by remember { mutableStateOf(nav.entries) }

    val real = state.hasComputers && !state.demoMode
    LaunchedEffect(lifecycle, real) {
        if (!real) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            repository.updateReviewPrompt { it.used(LocalDate.now().toEpochDay()) }
        }
    }

    // A drop while a chat is open counts even if its computer is back before the person
    // leaves. Only in front: links also drop while the app sleeps.
    val reading = nav.entries.mapNotNull { (it.route as? DetailRoute.Chat)?.key?.device }.toSet()
    LaunchedEffect(lifecycle, reading, state.demoMode) {
        if (state.demoMode) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            for (device in reading) launch {
                fleet.state
                    .map { fleet -> fleet.machines.firstOrNull { it.computer.device == device }?.presentedStatus }
                    .losses()
                    .collect { repository.updateReviewPrompt { it.hadTrouble(System.currentTimeMillis()) } }
            }
        }
    }

    LaunchedEffect(nav.entries, nav.tab) {
        val closed = closedChats(opened, nav.entries)
        opened = nav.entries
        if (closed.isEmpty() || fleet.state.value.demoMode) return@LaunchedEffect
        val left = closed.map(fleet.state.value::chatLeft)
        // Counted even when the person moves on at once.
        withContext(NonCancellable) {
            repository.updateReviewPrompt { saved ->
                left.fold(saved) { prompt, chat ->
                    when (chat) {
                        ChatLeft.FINISHED -> prompt.readFinishedChat()
                        ChatLeft.LOST -> prompt.hadTrouble(System.currentTimeMillis())
                        ChatLeft.OTHER -> prompt
                    }
                }
            }
        }
        if (activity == null || ChatLeft.FINISHED !in left) return@LaunchedEffect

        fun calm() = nav.restsOnHome && !isCovered && fleet.state.value.waitingCount == 0 &&
            lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
        delay(SETTLE_MS)
        if (!calm()) return@LaunchedEffect
        val crash = withContext(Dispatchers.IO) { lastCrash(context) }
        val prompt = repository.updateReviewPrompt { if (crash == null) it else it.hadTrouble(crash) }
        if (!prompt.due(System.currentTimeMillis())) return@LaunchedEffect
        StoreReview.ask(activity) {
            calm().also { ask ->
                if (ask) repository.updateReviewPrompt { it.didAsk(System.currentTimeMillis()) }
            }
        }
    }
}

/** When the app last crashed or froze, as far as Android remembers (Android 11 and later). */
private fun lastCrash(context: Context): Long? {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return null
    val manager = context.getSystemService(ActivityManager::class.java) ?: return null
    return manager.getHistoricalProcessExitReasons(null, 0, 0)
        .filter {
            it.reason == ApplicationExitInfo.REASON_CRASH ||
                it.reason == ApplicationExitInfo.REASON_CRASH_NATIVE ||
                it.reason == ApplicationExitInfo.REASON_ANR
        }
        .maxOfOrNull { it.timestamp }
}
