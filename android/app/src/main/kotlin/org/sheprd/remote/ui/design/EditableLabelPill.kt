package org.sheprd.remote.ui.design

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow

/** Two independent targets so a tap on the name never removes it. */
@Composable
fun EditableLabelPill(name: String, rename: () -> Unit, remove: () -> Unit) {
    val ink = Tokens.repoInk(name.lowercase()).current
    val tint = Tokens.repoTint(name.lowercase()).current
    Row(
        modifier = Modifier.clip(CircleShape).background(tint.copy(alpha = Tokens.Opacity.tint)),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = name, color = ink, style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false).clickable(onClickLabel = "Rename $name", onClick = rename)
                .sizeIn(minWidth = Tokens.Size.tapTargetAndroid).padding(start = Tokens.Space.xl, top = Tokens.Space.m, bottom = Tokens.Space.m),
        )
        Icon(
            Icons.Rounded.Close, contentDescription = "Remove $name", tint = ink,
            modifier = Modifier.clickable(onClick = remove).padding(horizontal = Tokens.Space.l, vertical = Tokens.Space.m)
                .size(Tokens.Icon.sm),
        )
    }
}
