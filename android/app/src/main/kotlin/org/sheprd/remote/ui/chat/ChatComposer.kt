package org.sheprd.remote.ui.chat

import android.net.Uri
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.sheprd.remote.ui.design.ComposerAction
import org.sheprd.remote.ui.design.ComposerBar
import org.sheprd.remote.ui.design.ComposerButton
import org.sheprd.remote.ui.design.ComposerPicture
import org.sheprd.remote.ui.design.ComposerPicturePending
import org.sheprd.remote.ui.design.ComposerPictureSize
import org.sheprd.remote.ui.design.ComposerPictures

/**
 * What the composer's one trailing button does. While the agent answers it is
 * Stop only with nothing drafted, so it never hides words or pictures waiting
 * to be sent.
 */
internal fun composerAction(
    answering: Boolean,
    empty: Boolean,
    dictation: Dictation.Phase = Dictation.Phase.IDLE,
): ComposerAction = when {
    dictation == Dictation.Phase.LISTENING -> ComposerAction.STOP_DICTATING
    dictation == Dictation.Phase.FINISHING -> ComposerAction.FINISH_DICTATING
    !empty -> ComposerAction.SEND
    answering -> ComposerAction.STOP
    else -> ComposerAction.DICTATE
}

/** The chat's [ComposerBar]: its + button, the pictures waiting to be sent, and what its button does. */
@Composable
internal fun ChatComposer(
    draft: String,
    onDraftChange: (String) -> Unit,
    placeholder: String,
    images: List<Uri>,
    pasting: Boolean,
    action: ComposerAction,
    canSend: Boolean,
    onAttach: () -> Unit,
    onRemoveImage: (Uri) -> Unit,
    onAction: () -> Unit,
    focusRequester: FocusRequester,
    context: DraftPicker? = null,
    modifier: Modifier = Modifier,
) {
    ComposerBar(
        value = draft,
        onValueChange = onDraftChange,
        placeholder = placeholder,
        action = action,
        onAction = onAction,
        modifier = modifier,
        actionEnabled = action != ComposerAction.SEND || canSend,
        focusRequester = focusRequester,
        selection = context?.field,
        onSelection = { if (context != null) context.field = it },
        pictures = if (images.isEmpty() && !pasting) null else ({ PictureStrip(images, pasting, onRemoveImage) }),
    ) {
        ComposerButton(Icons.Rounded.Add, "Add photos, context, commands, shortcuts or skills", onClick = onAttach)
    }
}

/** The pictures waiting to be sent, each with its own way out, and a spinner for one still being pasted. */
@Composable
private fun PictureStrip(images: List<Uri>, pasting: Boolean, onRemove: (Uri) -> Unit) {
    ComposerPictures {
        images.forEachIndexed { index, uri ->
            key(uri) { ComposerPicture(rememberThumbnail(uri), "Photo ${index + 1}", onRemove = { onRemove(uri) }) }
        }
        if (pasting) ComposerPicturePending()
    }
}

/** The picture at [uri] at thumbnail size, or null while it loads or when it cannot be read. */
@Composable
internal fun rememberThumbnail(uri: Uri): ImageBitmap? {
    val context = LocalContext.current
    val side = with(LocalDensity.current) { ComposerPictureSize.roundToPx() } * 2
    val thumbnail by produceState<ImageBitmap?>(null, uri, side) {
        value = withContext(Dispatchers.IO) { decodePicture(context, uri, side)?.asImageBitmap() }
    }
    return thumbnail
}
