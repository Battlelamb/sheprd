package org.sheprd.remote.ui.terminal

import android.os.SystemClock
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.HourglassEmpty
import androidx.compose.material.icons.filled.WarningAmber
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import kotlinx.coroutines.delay
import org.sheprd.remote.ui.design.EmptyState
import org.sheprd.remote.ui.theme.SheprdColors
import org.sheprd.terminal.TermWait

/**
 * Stands in for a terminal with no screen yet (iOS `TermWaitingView`): a
 * spinner at first, then why nothing came and a way to ask again, so it
 * never waits forever.
 */
@Composable
internal fun TermWaiting(
    problem: String?,
    link: () -> TermWait.Link?,
    askedAtMs: Long,
    onRetry: () -> Unit,
) {
    // Ticks so a wait that goes on too long is said without an event.
    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(askedAtMs) {
        while (true) {
            now = SystemClock.elapsedRealtime()
            delay(1_000)
        }
    }
    val wait = TermWait.of(problem, link(), now - askedAtMs)
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        val message = wait.message
        if (message == null) {
            CircularProgressIndicator(color = SheprdColors.StatusDone)
        } else {
            EmptyState(
                icon = if (wait == TermWait.Slow) Icons.Filled.HourglassEmpty else Icons.Filled.WarningAmber,
                title = when (wait) {
                    TermWait.Slow -> "Still waiting"
                    is TermWait.Refused -> "Terminal unavailable"
                    else -> "Computer unreachable"
                },
                message = message,
                actionLabel = "Try Again",
                onAction = onRetry,
            )
        }
    }
}
