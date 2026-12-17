package org.sheprd.remote.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.sp
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.sheprd.model.TextFile
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.LocalCodeFontFamily

/**
 * Reads a downloaded file off the UI thread with an upper byte bound before
 * allocating memory, returning [TextFile.Decoded.TooLarge] or [TextFile.Decoded.Binary]
 * when it cannot be shown as plain UTF-8 text.
 */
internal suspend fun readTextFile(file: File): TextFile.Decoded = withContext(Dispatchers.IO) {
    if (file.length() > TextFile.MAX_PREVIEW_BYTES.toLong()) return@withContext TextFile.Decoded.TooLarge
    val bytes = runCatching { file.readBytes() }.getOrNull() ?: return@withContext TextFile.Decoded.Binary
    TextFile.decode(bytes)
}

/**
 * Full-screen in-app viewer for plain-text, Markdown, log, config, and source
 * files opened from chat or the Library. While [text] is null, [waiting] shows
 * download progress, an error, or fallback actions.
 */
@Composable
internal fun TextFilePage(
    title: String,
    filename: String,
    text: String?,
    onDismiss: () -> Unit,
    onShare: (() -> Unit)? = null,
    onOpenExternal: (() -> Unit)? = null,
    waiting: @Composable () -> Unit = {},
    footer: (@Composable () -> Unit)? = null,
) {
    val context = LocalContext.current
    var copied by remember(title, text) { mutableStateOf(false) }
    var copyError by remember(title, text) { mutableStateOf<String?>(null) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(2000)
            copied = false
        }
    }
    LaunchedEffect(copyError) {
        if (copyError != null) {
            delay(4000)
            copyError = null
        }
    }
    val prose = remember(filename) { TextFile.isProse(filename) }

    Surface(color = MaterialTheme.colorScheme.surface, modifier = Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .statusBarsPadding()
                    .padding(horizontal = Tokens.Space.xs, vertical = Tokens.Space.xs),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(Tokens.Space.xs),
            ) {
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Rounded.Close, contentDescription = "Close")
                }
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (text != null) {
                    IconButton(onClick = {
                        if (!TextFile.fitsClipboard(text)) {
                            copied = false
                            copyError = "File is too large to copy to the clipboard. Use Share or Save instead."
                        } else if (copyText(context, title, text)) {
                            copyError = null
                            copied = true
                        } else {
                            copied = false
                            copyError = "Couldn’t copy to the clipboard. Use Share or Save instead."
                        }
                    }) {
                        Icon(
                            if (copied) Icons.Rounded.Check else Icons.Rounded.ContentCopy,
                            contentDescription = if (copied) "Copied" else "Copy",
                        )
                    }
                }
                if (onShare != null) {
                    IconButton(onClick = onShare) {
                        Icon(Icons.Rounded.Share, contentDescription = "Share")
                    }
                }
                if (onOpenExternal != null) {
                    IconButton(onClick = onOpenExternal) {
                        Icon(Icons.AutoMirrored.Rounded.OpenInNew, contentDescription = "Open in another app")
                    }
                }
            }
            HorizontalDivider()
            copyError?.let { message ->
                Text(
                    text = message,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onErrorContainer,
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.errorContainer)
                        .padding(horizontal = Tokens.Space.xl, vertical = Tokens.Space.s)
                        .semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            Box(
                Modifier
                    .weight(1f)
                    .fillMaxWidth(),
                contentAlignment = Alignment.Center,
            ) {
                if (text == null) {
                    waiting()
                } else {
                    val contentModifier = Modifier
                        .fillMaxSize()
                        .verticalScroll(rememberScrollState())
                        .then(if (footer == null) Modifier.navigationBarsPadding() else Modifier)
                        .padding(horizontal = Tokens.Space.xl, vertical = Tokens.Space.l)
                    Box(contentModifier) {
                        SelectionContainer {
                            if (prose) {
                                Text(
                                    text = text,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            } else {
                                Text(
                                    text = text,
                                    fontFamily = LocalCodeFontFamily.current,
                                    fontSize = 13.sp,
                                    lineHeight = 19.sp,
                                    color = MaterialTheme.colorScheme.onSurface,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }
                    }
                }
            }
            if (footer != null) {
                HorizontalDivider()
                Box(Modifier.fillMaxWidth().navigationBarsPadding()) {
                    footer()
                }
            }
        }
    }
}
