package org.sheprd.remote.ui.chat

import android.annotation.SuppressLint
import android.graphics.Color as AndroidColor
import android.util.LruCache
import android.webkit.WebView
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.sheprd.fleetlog.FleetLogNative
import org.sheprd.model.DiagramFence
import org.sheprd.model.MarkdownBlock

/** The tallest a diagram draws in the chat, as on the desktop; taller ones open full screen. */
private const val MAX_HEIGHT_DP = 480

private enum class DiagramTab { Diagram, Source }

/**
 * Drawings by fence text and palette, so scrolling back or a message's next
 * revision does not draw a diagram again. A refusal is kept too ([NONE]),
 * so a fence that stays code is not asked again.
 */
private object DiagramCache {
    val NONE = DiagramFence.Drawn("", 0f, 0f)
    private val drawn = LruCache<Pair<String, Boolean>, DiagramFence.Drawn>(32)

    fun cached(block: MarkdownBlock.Code, dark: Boolean): DiagramFence.Drawn? = drawn.get(key(block, dark))

    fun draw(block: MarkdownBlock.Code, dark: Boolean): DiagramFence.Drawn {
        cached(block, dark)?.let { return it }
        val made = DiagramFence.drawn(FleetLogNative.call(DiagramFence.request(block, dark))) ?: NONE
        drawn.put(key(block, dark), made)
        return made
    }

    private fun key(block: MarkdownBlock.Code, dark: Boolean) = "${block.language.orEmpty().lowercase()}\n${block.text}" to dark
}

/**
 * A closed ```` ```mermaid ```` or DOT fence drawn by the desktop's diagram
 * crate, with a Diagram | Source switch; a tap opens it full screen to zoom.
 * It shows [code] while it draws, and for good when the library is missing or
 * refuses the fence.
 */
@Composable
internal fun DiagramFenceCard(block: MarkdownBlock.Code, code: @Composable () -> Unit) {
    val dark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val drawn by produceState(DiagramCache.cached(block, dark), block, dark) {
        value = withContext(Dispatchers.Default) { DiagramCache.draw(block, dark) }
    }
    val picture = drawn?.takeIf { it !== DiagramCache.NONE }
    if (picture == null) {
        code()
        return
    }
    var tab by remember { mutableStateOf(DiagramTab.Diagram) }
    var opened by remember { mutableStateOf(false) }
    Surface(color = MaterialTheme.colorScheme.surfaceVariant, shape = MaterialTheme.shapes.medium, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    block.language.orEmpty(),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f),
                )
                DiagramTabs(tab) { tab = it }
            }
            Spacer(Modifier.height(6.dp))
            when (tab) {
                DiagramTab.Diagram -> Box(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(max = MAX_HEIGHT_DP.dp)
                        .aspectRatio(picture.width / picture.height, matchHeightConstraintsFirst = picture.height > picture.width),
                ) {
                    DiagramPage(picture, zoomable = false, modifier = Modifier.fillMaxSize())
                    // Over the page, so the list keeps its scrolling and a tap opens it full screen.
                    Box(Modifier.fillMaxSize().clickable(onClickLabel = "Open diagram") { opened = true })
                }
                DiagramTab.Source -> code()
            }
        }
    }
    if (opened) {
        Dialog(onDismissRequest = { opened = false }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
            Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
                Box(Modifier.fillMaxSize()) {
                    DiagramPage(picture, zoomable = true, modifier = Modifier.fillMaxSize().padding(top = 48.dp))
                    IconButton(onClick = { opened = false }, modifier = Modifier.align(Alignment.TopStart)) {
                        Icon(Icons.Default.Close, contentDescription = "Close")
                    }
                }
            }
        }
    }
}

@Composable
private fun DiagramTabs(tab: DiagramTab, onPick: (DiagramTab) -> Unit) {
    SingleChoiceSegmentedButtonRow {
        DiagramTab.entries.forEachIndexed { index, entry ->
            SegmentedButton(
                selected = tab == entry,
                onClick = { onPick(entry) },
                shape = SegmentedButtonDefaults.itemShape(index, DiagramTab.entries.size),
                icon = {},
            ) { Text(entry.name, style = MaterialTheme.typography.labelSmall) }
        }
    }
}

/** The SVG in a page with no scripts, files, or network; [zoomable] lets a pinch zoom it. */
@SuppressLint("ClickableViewAccessibility")
@Composable
private fun DiagramPage(picture: DiagramFence.Drawn, zoomable: Boolean, modifier: Modifier) {
    val page = remember(picture) { DiagramFence.page(picture) }
    AndroidView(
        modifier = modifier,
        factory = { context ->
            WebView(context).apply {
                setBackgroundColor(AndroidColor.TRANSPARENT)
                settings.javaScriptEnabled = false
                settings.blockNetworkLoads = true
                settings.allowFileAccess = false
                settings.allowContentAccess = false
                settings.domStorageEnabled = false
                settings.setSupportZoom(zoomable)
                settings.builtInZoomControls = zoomable
                settings.displayZoomControls = false
                settings.useWideViewPort = false
                isVerticalScrollBarEnabled = zoomable
                isHorizontalScrollBarEnabled = zoomable
                if (!zoomable) setOnTouchListener { _, _ -> true }
            }
        },
        update = { view ->
            if (view.tag != page) {
                view.tag = page
                view.loadDataWithBaseURL(null, page, "text/html", "utf-8", null)
            }
        },
        onRelease = { it.destroy() },
    )
}
