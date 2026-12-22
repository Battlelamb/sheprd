package org.sheprd.remote.ui.terminal

import android.app.Activity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.WarningAmber
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import org.sheprd.model.PaneKey
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.FleetUiState
import org.sheprd.remote.data.MachineLinkState
import org.sheprd.remote.data.TermViewState
import org.sheprd.remote.ui.design.BannerCard
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.SheprdColors
import org.sheprd.terminal.TermLink
import org.sheprd.terminal.TermProgram
import org.sheprd.terminal.TermProgramWatch
import org.sheprd.terminal.TermSendQueue

/**
 * Keeps [typing] told of the way to its terminal while the screen shows it,
 * and discards what waits when the person leaves or the app [locks]. A
 * rotation does neither.
 */
@Composable
internal fun TermTypingLink(fleet: FleetController, key: PaneKey, terminal: StateFlow<TermViewState>, typing: TermTyping, locks: Boolean) {
    val activity = LocalContext.current as? Activity
    DisposableEffect(typing) {
        typing.enter()
        onDispose { if (activity?.isChangingConfigurations != true) typing.leave() }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_START) { typing.enter() }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) {
        if (locks && activity?.isChangingConfigurations != true) typing.leave()
    }
    LaunchedEffect(typing) {
        val watch = TermProgramWatch()
        combine(fleet.state, terminal) { state, term -> state.termWay(key, term) }.distinctUntilChanged().collect { way ->
            // First, so input typed for a program that ended never goes to what follows it.
            if (watch.ended(way.program, way.fresh)) typing.programEnded()
            typing.relink(way.link)
        }
    }
}

/** The way to a terminal, and what its computer last said runs in it; [fresh] when it said so since it connected. */
private data class TermWay(val link: TermLink, val program: TermProgram, val fresh: Boolean)

private fun FleetUiState.termWay(key: PaneKey, term: TermViewState): TermWay {
    val machine = machines.firstOrNull { it.computer.device == key.device }
    val online = machine?.status == MachineLinkState.ONLINE
    val fresh = online && machine?.homeLive == true
    return TermWay(
        link = TermLink.of(
            paired = machine != null && machine.status != MachineLinkState.REVOKED,
            online = online,
            shown = term.live && fresh,
            refused = term.problem != null,
        ),
        program = TermProgram.of(key.pane, machine?.home?.workspaces.orEmpty().flatMap { it.terminals }),
        fresh = fresh,
    )
}

/**
 * Says that typed input waits for the computer and, once it may no longer go
 * by itself, asks whether to send or discard it.
 */
@Composable
internal fun TermHeldInput(typing: TermTyping) {
    val hold = typing.hold
    when {
        hold != null -> BannerCard(
            icon = Icons.Filled.WarningAmber,
            tone = SheprdColors.StatusWorking,
            title = "Not sent yet",
            body = when (hold) {
                TermSendQueue.Hold.STALE -> "You typed this more than 30 seconds ago, while the computer was out of reach."
                TermSendQueue.Hold.UNSURE -> "The keys before this may or may not have reached the computer."
            } + if (typing.connected) "" else " You can send it once the computer is connected.",
            modifier = Modifier.background(SheprdColors.TerminalSurface).padding(Tokens.Space.s),
            actionLabel = if (typing.connected) "Send" else "Discard",
            onAction = if (typing.connected) typing::sendHeld else typing::discard,
            secondaryActionLabel = if (typing.connected) "Discard" else null,
            onSecondaryAction = if (typing.connected) typing::discard else null,
        )
        typing.waiting -> TermNotice("Waiting for the computer. What you type is sent if it is back within 30 seconds.", warning = false)
    }
}
