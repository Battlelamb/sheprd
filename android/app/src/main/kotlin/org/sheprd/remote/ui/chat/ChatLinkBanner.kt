package org.sheprd.remote.ui.chat

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.LinkOff
import androidx.compose.material.icons.filled.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshDefaults
import androidx.compose.material3.pulltorefresh.rememberPullToRefreshState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.sheprd.remote.data.MachineLinkState

/** What the chat says about the link to its computer, or `null` while it is fine. */
internal data class ChatLinkNotice(val kind: Kind, val title: String, val detail: String?) {
    enum class Kind { CONNECTING, OFFLINE, UNPAIRED }

    companion object {
        /**
         * The notice for a chat on [computer] whose link is [status]. Connecting is only
         * mentioned once it has lasted past the grace period ([patient]), so a quick
         * reconnect never flashes a banner.
         */
        fun of(status: MachineLinkState?, computer: String, diagnostic: String?, patient: Boolean): ChatLinkNotice? = when (status) {
            MachineLinkState.OFFLINE -> ChatLinkNotice(
                Kind.OFFLINE,
                "Can't reach $computer",
                diagnostic?.takeIf { it.isNotBlank() } ?: "Chat messages can wait on this phone. Retrying…",
            )
            MachineLinkState.CONNECTING -> if (patient) ChatLinkNotice(Kind.CONNECTING, "Connecting to $computer…", null) else null
            MachineLinkState.REVOKED -> ChatLinkNotice(Kind.UNPAIRED, "$computer unpaired this phone", "Pair it again from Settings.")
            MachineLinkState.ONLINE, MachineLinkState.OUTDATED, null -> null
        }

        /** How long a link may connect before the chat says so. */
        const val GRACE_MS = 1_500L
    }
}

/** A strip under the session ribbon while the chat's computer can't be reached. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ChatLinkBanner(
    status: MachineLinkState?, computer: String, diagnostic: String?, refreshing: Boolean, problem: String?,
) {
    var patient by remember { mutableStateOf(false) }
    LaunchedEffect(status) {
        patient = false
        if (status == MachineLinkState.CONNECTING) {
            delay(ChatLinkNotice.GRACE_MS)
            patient = true
        }
    }
    val notice = ChatLinkNotice.of(status, computer, diagnostic, patient)
    if (notice == null && problem != null) {
        Text(problem, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(12.dp))
    } else if (notice == null && refreshing && status != MachineLinkState.OUTDATED) {
        // Use the native fully pulled indicator without installing a gesture on the transcript.
        val refresh = rememberPullToRefreshState()
        LaunchedEffect(refresh) { refresh.snapTo(1f) }
        Box(Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
            PullToRefreshDefaults.Indicator(
                state = refresh, isRefreshing = true, threshold = 40.dp,
                modifier = Modifier.testTag("chat-refresh").semantics { contentDescription = "Updating chat" },
            )
        }
    }
    var shown by remember { mutableStateOf(notice) }
    if (notice != null) shown = notice
    AnimatedVisibility(
        visible = notice != null,
        enter = expandVertically() + fadeIn(),
        exit = shrinkVertically() + fadeOut(),
    ) {
        shown?.let { LinkStrip(it) }
    }
}

@Composable
private fun LinkStrip(notice: ChatLinkNotice) {
    val colors = MaterialTheme.colorScheme
    val (background, content) = when (notice.kind) {
        ChatLinkNotice.Kind.CONNECTING -> colors.secondaryContainer to colors.onSecondaryContainer
        ChatLinkNotice.Kind.OFFLINE, ChatLinkNotice.Kind.UNPAIRED -> colors.errorContainer to colors.onErrorContainer
    }
    Surface(
        color = background,
        contentColor = content,
        modifier = Modifier
            .fillMaxWidth()
            .testTag("chat-link-banner")
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            when (notice.kind) {
                ChatLinkNotice.Kind.CONNECTING -> CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = content)
                ChatLinkNotice.Kind.OFFLINE -> Icon(Icons.Default.WifiOff, contentDescription = null, modifier = Modifier.size(18.dp))
                ChatLinkNotice.Kind.UNPAIRED -> Icon(Icons.Default.LinkOff, contentDescription = null, modifier = Modifier.size(18.dp))
            }
            Column(Modifier.weight(1f)) {
                Text(notice.title, style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold), maxLines = 1, overflow = TextOverflow.Ellipsis)
                notice.detail?.let { Text(it, style = MaterialTheme.typography.labelSmall, maxLines = 2, overflow = TextOverflow.Ellipsis) }
            }
        }
    }
}
