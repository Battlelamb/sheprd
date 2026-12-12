package org.sheprd.remote.ui.chat

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import android.util.LruCache
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.outlined.BrokenImage
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.sheprd.model.ChatImage
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import kotlin.math.abs

/** Where decoding a picture got to. */
private sealed interface PictureState {
    data object Loading : PictureState
    data class Ready(val bitmap: Bitmap) : PictureState
    data object Failed : PictureState
}

/**
 * Chat-row bitmaps, bounded by bytes, so scrolling back up shows a picture
 * at once instead of decoding it again. Keyed by the image itself: its
 * base64 string caches its hash, and equal pictures share one bitmap. The
 * key keeps that string alive too, so it counts toward the bound: one byte
 * per character, as base64 is ASCII and the JVM stores it compactly.
 */
private val rowBitmaps = object : LruCache<ChatImage, Bitmap>(32 * 1024 * 1024) {
    override fun sizeOf(key: ChatImage, value: Bitmap): Int = value.allocationByteCount + key.data.length
}

/** Decodes `image` no larger than `maxSide` pixels on its longest side; call off the main thread. */
private fun decodePicture(image: ChatImage, maxSide: Int): Bitmap? =
    PictureDecoding.bytes(image)?.let { decodePicture(it, maxSide) }

/** Decodes a picture file's `bytes` no larger than `maxSide` pixels on its longest side; call off the main thread. */
internal fun decodePicture(bytes: ByteArray, maxSide: Int): Bitmap? = decodePicture(ImageDecoder.createSource(ByteBuffer.wrap(bytes)), maxSide)

/** Decodes a picture `file`, as [decodePicture] does its bytes. */
internal fun decodePicture(file: File, maxSide: Int): Bitmap? = decodePicture(ImageDecoder.createSource(file), maxSide)

/** Decodes the picture at `uri`, as [decodePicture] does its bytes. */
internal fun decodePicture(context: Context, uri: Uri, maxSide: Int): Bitmap? = try {
    decodePicture(ImageDecoder.createSource(context.contentResolver, uri), maxSide)
} catch (_: SecurityException) {
    // A picked photo stops being readable once the app that shared it takes it back.
    null
}

private fun decodePicture(source: ImageDecoder.Source, maxSide: Int): Bitmap? {
    return try {
        // Decoded straight at the fitted size, so a picture claiming huge
        // dimensions never allocates more than `maxSide` on its long side.
        ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
            val (width, height) = PictureDecoding.fittedSize(info.size.width, info.size.height, maxSide)
            decoder.setTargetSize(width, height)
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        }
    } catch (_: IOException) {
        null
    } catch (_: IllegalArgumentException) {
        null
    } catch (_: OutOfMemoryError) {
        null
    }
}

@Composable
private fun rememberPicture(image: ChatImage, maxSide: Int, cache: Boolean): PictureState {
    val cached = remember(image) { if (cache) rowBitmaps.get(image) else null }
    val state by produceState<PictureState>(cached?.let { PictureState.Ready(it) } ?: PictureState.Loading, image, maxSide) {
        if (value is PictureState.Ready) return@produceState
        val bitmap = withContext(Dispatchers.Default) { decodePicture(image, maxSide) }
        if (bitmap != null && cache) rowBitmaps.put(image, bitmap)
        value = bitmap?.let { PictureState.Ready(it) } ?: PictureState.Failed
    }
    return state
}

/** A picture in the chat list, centered and up to 280 dp tall, with its caption's title; a tap opens it full screen. */
@Composable
internal fun ChatPictureRow(picture: ChatPicture, onOpen: () -> Unit) {
    val title = picture.title
    Column(
        verticalArrangement = Arrangement.spacedBy(4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
    ) {
        when (val state = rememberPicture(picture.image, PictureDecoding.ROW_MAX_SIDE, cache = true)) {
            is PictureState.Ready -> Image(
                bitmap = remember(state.bitmap) { state.bitmap.asImageBitmap() },
                contentDescription = title ?: "Picture",
                contentScale = ContentScale.Fit,
                modifier = Modifier
                    .heightIn(max = 280.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .clickable(onClickLabel = "Show full screen", onClick = onOpen),
            )
            PictureState.Loading -> Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(180.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.surfaceVariant)
                    .semantics { contentDescription = "Loading picture" },
            ) {
                CircularProgressIndicator(strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
            }
            PictureState.Failed -> Surface(
                color = MaterialTheme.colorScheme.surfaceVariant,
                shape = RoundedCornerShape(12.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                ) {
                    Icon(Icons.Outlined.BrokenImage, contentDescription = null, modifier = Modifier.size(18.dp))
                    Text(
                        "Picture can't be shown (${picture.image.mimeType})",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }
        if (title != null) {
            Text(
                title,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/**
 * The chat's pictures on black, one at a time, as iOS `ImageViewer` shows
 * them: swipe left and right between them, pinch or double-tap to zoom,
 * drag to look around, pull down or tap ✕ or Back to close, and tap to
 * hide or show the controls. Only the page shown and its neighbours while
 * swiping are decoded, so a chat of many large pictures stays bounded.
 */
@Composable
internal fun ChatPictureViewer(pictures: List<ChatPicture>, startEntryId: Long, onDismiss: () -> Unit) {
    if (pictures.isEmpty()) {
        LaunchedEffect(Unit) { onDismiss() }
        return
    }
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        PictureViewerContent(pictures, startEntryId, onDismiss)
    }
}

@Composable
private fun PictureViewerContent(pictures: List<ChatPicture>, startEntryId: Long, onDismiss: () -> Unit) {
    val start = pictures.indexOfFirst { it.entryId == startEntryId }.coerceAtLeast(0)
    val pager = rememberPagerState(initialPage = start) { pictures.size }
    var chromeHidden by remember { mutableStateOf(false) }
    Box(Modifier.fillMaxSize().background(Color.Black)) {
        HorizontalPager(
            state = pager,
            key = { pictures[it].entryId },
            modifier = Modifier.fillMaxSize(),
        ) { page ->
            ZoomablePicture(
                picture = pictures[page],
                onTap = { chromeHidden = !chromeHidden },
                onPulledDown = onDismiss,
            )
        }
        val current = pictures.getOrNull(pager.currentPage)
        AnimatedVisibility(
            visible = !chromeHidden,
            enter = fadeIn(),
            exit = fadeOut(),
            modifier = Modifier.align(Alignment.TopCenter),
        ) {
            Box(Modifier.fillMaxWidth().statusBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp)) {
                FilledIconButton(
                    onClick = onDismiss,
                    colors = IconButtonDefaults.filledIconButtonColors(
                        containerColor = Color.White.copy(alpha = 0.18f),
                        contentColor = Color.White,
                    ),
                    modifier = Modifier.align(Alignment.CenterStart),
                ) {
                    Icon(Icons.Default.Close, contentDescription = "Close")
                }
                if (pictures.size > 1) {
                    Surface(
                        color = Color.White.copy(alpha = 0.18f),
                        contentColor = Color.White,
                        shape = CircleShape,
                        modifier = Modifier.align(Alignment.Center),
                    ) {
                        Text(
                            "${pager.currentPage + 1} of ${pictures.size}",
                            style = MaterialTheme.typography.labelLarge,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                        )
                    }
                }
            }
        }
        if (current?.title != null) {
            AnimatedVisibility(
                visible = !chromeHidden,
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier.align(Alignment.BottomCenter),
            ) {
                PictureCaption(current, Modifier.navigationBarsPadding().padding(horizontal = 20.dp, vertical = 12.dp))
            }
        }
    }
}

/** What the agent said a picture shows: the title line, then detail a tap opens in full. */
@Composable
private fun PictureCaption(picture: ChatPicture, modifier: Modifier = Modifier) {
    var expanded by remember(picture.entryId) { mutableStateOf(false) }
    Surface(
        color = Color.Black.copy(alpha = 0.6f),
        contentColor = Color.White,
        shape = RoundedCornerShape(22.dp),
        modifier = modifier
            .widthIn(max = 640.dp)
            .fillMaxWidth()
            .clickable(onClickLabel = if (expanded) "Show less" else "Show more") { expanded = !expanded },
    ) {
        Column(
            verticalArrangement = Arrangement.spacedBy(3.dp),
            modifier = Modifier
                .heightIn(max = if (expanded) 320.dp else 120.dp)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 12.dp),
        ) {
            Text(
                picture.title.orEmpty(),
                style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.SemiBold),
                maxLines = if (expanded) Int.MAX_VALUE else 2,
                overflow = TextOverflow.Ellipsis,
            )
            picture.detail?.let {
                Text(
                    it,
                    style = MaterialTheme.typography.bodyMedium,
                    color = Color.White.copy(alpha = 0.75f),
                    maxLines = if (expanded) Int.MAX_VALUE else 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

private const val MAX_ZOOM = 5f
private const val DOUBLE_TAP_ZOOM = 2.5f

@Composable
private fun ZoomablePicture(picture: ChatPicture, onTap: () -> Unit, onPulledDown: () -> Unit) {
    // While the larger decode runs, show the chat row's bitmap if it is still cached.
    val placeholder = remember(picture.image) { rowBitmaps.get(picture.image) }
    val state = rememberPicture(picture.image, PictureDecoding.VIEWER_MAX_SIDE, cache = false)
    val bitmap = (state as? PictureState.Ready)?.bitmap ?: placeholder
    if (bitmap == null) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            if (state is PictureState.Failed) {
                Text("Picture can't be shown", color = Color.White)
            } else {
                CircularProgressIndicator(color = Color.White)
            }
        }
        return
    }
    ZoomableBitmap(bitmap, description = picture.title ?: "Picture", key = picture.entryId, onTap = onTap, onPulledDown = onPulledDown)
}

/**
 * One picture fit to the screen. Two fingers zoom and pan; zoomed in, one
 * finger pans; at full size, a horizontal swipe goes to the pager and a
 * downward pull past a threshold closes the viewer. [key] names the picture,
 * whose bitmap may be swapped for a sharper one.
 */
@Composable
internal fun ZoomableBitmap(bitmap: Bitmap, description: String, key: Any, onTap: () -> Unit, onPulledDown: () -> Unit) {
    val scope = rememberCoroutineScope()
    val touchSlop = LocalViewConfiguration.current.touchSlop
    var size by remember { mutableStateOf(IntSize.Zero) }
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    val pull = remember { Animatable(0f) }
    val aspect = bitmap.width.toFloat() / bitmap.height.coerceAtLeast(1)

    fun clamp(value: Offset, at: Float): Offset {
        if (size == IntSize.Zero) return value
        val boxAspect = size.width.toFloat() / size.height.coerceAtLeast(1)
        val fittedWidth = if (aspect > boxAspect) size.width.toFloat() else size.height * aspect
        val fittedHeight = if (aspect > boxAspect) size.width / aspect else size.height.toFloat()
        val maxX = ((fittedWidth * at - size.width) / 2).coerceAtLeast(0f)
        val maxY = ((fittedHeight * at - size.height) / 2).coerceAtLeast(0f)
        return Offset(value.x.coerceIn(-maxX, maxX), value.y.coerceIn(-maxY, maxY))
    }

    Image(
        bitmap = remember(bitmap) { bitmap.asImageBitmap() },
        contentDescription = description,
        contentScale = ContentScale.Fit,
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { size = it }
            .pointerInput(key) {
                detectTapGestures(
                    onTap = { onTap() },
                    onDoubleTap = { tap ->
                        if (scale > 1.01f) {
                            scale = 1f
                            offset = Offset.Zero
                        } else {
                            val center = Offset(size.width / 2f, size.height / 2f)
                            scale = DOUBLE_TAP_ZOOM
                            offset = clamp((tap - center) * (1 - DOUBLE_TAP_ZOOM), DOUBLE_TAP_ZOOM)
                        }
                    },
                )
            }
            .pointerInput(key) {
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false)
                    // At full size with one finger: undecided, then a pull down or a swipe for the pager.
                    var travel = Offset.Zero
                    var pulling = false
                    var swiping = false
                    do {
                        val event = awaitPointerEvent()
                        val fingers = event.changes.count { it.pressed }
                        if (event.changes.any { it.isConsumed }) break
                        // The last finger lifted: no centroid to zoom around, and nothing to move.
                        if (fingers == 0) continue
                        if (fingers > 1 || scale > 1.01f) {
                            val zoom = event.calculateZoom()
                            val pan = event.calculatePan()
                            val centroid = event.calculateCentroid() - Offset(size.width / 2f, size.height / 2f)
                            val next = (scale * zoom).coerceIn(1f, MAX_ZOOM)
                            val ratio = next / scale
                            offset = clamp(centroid * (1 - ratio) + offset * ratio + pan, next)
                            scale = next
                            event.changes.forEach { if (it.positionChanged()) it.consume() }
                        } else if (!swiping) {
                            travel += event.calculatePan()
                            if (!pulling && travel.getDistance() > touchSlop) {
                                if (travel.y > 0 && abs(travel.y) > abs(travel.x) * 1.5f) pulling = true else swiping = true
                            }
                            if (pulling) {
                                scope.launch { pull.snapTo(travel.y.coerceAtLeast(0f)) }
                                event.changes.forEach { if (it.positionChanged()) it.consume() }
                            }
                        }
                    } while (event.changes.any { it.pressed })
                    if (scale <= 1.01f) {
                        scale = 1f
                        offset = Offset.Zero
                    }
                    if (pulling) {
                        if (pull.value > size.height * 0.15f) onPulledDown() else scope.launch { pull.animateTo(0f) }
                    }
                }
            }
            .graphicsLayer {
                scaleX = scale
                scaleY = scale
                translationX = offset.x
                translationY = offset.y + pull.value
                alpha = 1f - (pull.value / (size.height.coerceAtLeast(1) * 0.6f)).coerceIn(0f, 0.5f)
            },
    )
}
