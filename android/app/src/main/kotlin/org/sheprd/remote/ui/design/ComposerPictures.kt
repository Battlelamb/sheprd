package org.sheprd.remote.ui.design

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** The side of a picture waiting in a [ComposerBar]. */
internal val ComposerPictureSize = 56.dp

/** The row of pictures above a [ComposerBar]'s draft, scrolling when they do not fit. */
@Composable
internal fun ComposerPictures(content: @Composable RowScope.() -> Unit) {
    Row(
        Modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(Tokens.Space.m),
        content = content,
    )
}

/**
 * One waiting picture, or a glyph while [bitmap] is not there. All of it
 * removes the picture, as the ✕ alone is too small to touch.
 */
@Composable
internal fun ComposerPicture(bitmap: ImageBitmap?, name: String, onRemove: () -> Unit) {
    PictureTile(
        Modifier
            .clickable(role = Role.Button, onClickLabel = "Remove", onClick = onRemove)
            .semantics { contentDescription = name },
    ) {
        if (bitmap == null) {
            Icon(
                Icons.Outlined.Image,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(Tokens.Icon.md),
            )
        } else {
            Image(bitmap, contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
        }
        Box(
            Modifier
                .align(Alignment.TopEnd)
                .padding(Tokens.Space.xs)
                .size(18.dp)
                .background(Color.Black.copy(alpha = 0.6f), CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Rounded.Close, contentDescription = null, tint = Color.White, modifier = Modifier.size(Tokens.Icon.xs))
        }
    }
}

/** Stands for a picture still being read. */
@Composable
internal fun ComposerPicturePending() {
    PictureTile(Modifier.semantics { contentDescription = "Adding photo" }) {
        CircularProgressIndicator(Modifier.size(Tokens.Icon.md), strokeWidth = 2.dp)
    }
}

@Composable
private fun PictureTile(modifier: Modifier, content: @Composable BoxScope.() -> Unit) {
    Box(
        Modifier
            .size(ComposerPictureSize)
            .clip(RoundedCornerShape(Tokens.Radius.md))
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f))
            .then(modifier),
        contentAlignment = Alignment.Center,
        content = content,
    )
}
