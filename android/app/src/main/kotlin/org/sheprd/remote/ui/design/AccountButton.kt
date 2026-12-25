package org.sheprd.remote.ui.design

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import org.sheprd.remote.R
import org.sheprd.remote.ui.theme.SheprdTheme

/** What the dot on the person's avatar says of their computers; [label] is read with it. */
enum class AccountLink(val label: String) {
    CONNECTED("Connected"),
    CONNECTING("Connecting to a computer"),
    OFFLINE("Every computer offline"),
    ATTENTION("A computer needs a look"),
}

/**
 * Who uses the app, as the GitHub account in use names them; [login] is null
 * while GitHub is connected but has not said whose it is. [photo] is the
 * account's picture's address, if it has one anyone may load.
 */
@Immutable
data class AccountPerson(val login: String?, val photo: String? = null)

/** What an [AccountAvatar] draws beneath, or in place of, a GitHub picture. */
internal enum class AccountFace {
    /** The default, for a person no GitHub account names. */
    FIGURE,

    /** GitHub's mark: an account is connected and its picture is on its way. */
    GITHUB,

    /** The login's initial: an account with no picture, or one that did not load. */
    INITIAL,
    ;

    companion object {
        fun of(person: AccountPerson?, photoFailed: Boolean): AccountFace = when {
            person == null -> FIGURE
            person.login == null -> GITHUB
            person.photo != null && !photoFailed -> GITHUB
            else -> INITIAL
        }
    }
}

/** The person's GitHub picture, or their [AccountFace] without one, with the dot of [link]. */
@Composable
fun AccountAvatar(person: AccountPerson?, link: AccountLink, modifier: Modifier = Modifier, size: Dp = Tokens.Size.iconCircle) {
    val dot = when (link) {
        AccountLink.CONNECTED -> Tokens.Status.idle
        AccountLink.CONNECTING, AccountLink.OFFLINE -> Tokens.Status.unknown
        AccountLink.ATTENTION -> Tokens.Tone.held
    }.current
    var photoFailed by remember(person?.photo) { mutableStateOf(false) }
    Box(modifier.size(size)) {
        Box(Modifier.size(size).clip(CircleShape), contentAlignment = Alignment.Center) {
            AccountFaceMark(AccountFace.of(person, photoFailed), person?.login, size)
            if (person?.photo != null) {
                AsyncImage(
                    model = person.photo,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    onError = { photoFailed = true },
                    modifier = Modifier.size(size),
                )
            }
        }
        Box(
            modifier = Modifier
                .align(Alignment.BottomEnd)
                .size(size * 0.33f)
                .clip(CircleShape)
                .background(MaterialTheme.colorScheme.background)
                .padding(2.dp)
                .clip(CircleShape)
                .background(dot),
        )
    }
}

@Composable
private fun AccountFaceMark(face: AccountFace, login: String?, size: Dp) {
    val scheme = MaterialTheme.colorScheme
    when (face) {
        AccountFace.FIGURE -> {
            val ink = scheme.onSecondaryContainer
            // Head and shoulders, cropped by the circle as a portrait is.
            Canvas(Modifier.size(size).background(scheme.secondaryContainer)) {
                val side = this.size.width
                drawCircle(ink, radius = side * 0.18f, center = Offset(side * 0.5f, side * 0.39f))
                drawOval(ink, topLeft = Offset(side * 0.17f, side * 0.65f), size = Size(side * 0.66f, side * 0.62f))
            }
        }
        AccountFace.GITHUB -> Box(Modifier.size(size).background(scheme.surfaceContainerHighest), contentAlignment = Alignment.Center) {
            Icon(
                painterResource(R.drawable.ic_github_mark),
                contentDescription = null,
                tint = scheme.onSurface,
                modifier = Modifier.size(size * Tokens.Ratio.tileGlyph),
            )
        }
        AccountFace.INITIAL -> Box(Modifier.size(size).background(scheme.primary), contentAlignment = Alignment.Center) {
            Text(
                login?.firstOrNull { it.isLetterOrDigit() }?.uppercase() ?: "?",
                color = scheme.onPrimary,
                fontWeight = FontWeight.SemiBold,
                fontSize = (size.value * 0.42f).sp,
            )
        }
    }
}

/** The avatar at the end of each tab's header, which opens the account sheet and, from it, Settings. */
@Composable
fun AccountButton(person: AccountPerson?, link: AccountLink, onClick: () -> Unit, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .size(Tokens.Size.tapTargetAndroid)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClickLabel = "Open account and settings", onClick = onClick)
            .semantics { contentDescription = "Account and settings. ${link.label}" },
        contentAlignment = Alignment.Center,
    ) {
        AccountAvatar(person, link)
    }
}

@Preview(name = "Account button")
@Composable
private fun AccountButtonPreview() {
    SheprdTheme {
        Row(Modifier.padding(Tokens.Space.xl), horizontalArrangement = Arrangement.spacedBy(Tokens.Space.l)) {
            AccountLink.entries.forEach { AccountButton(AccountPerson("octocat"), it, onClick = {}) }
            AccountButton(AccountPerson(login = null), AccountLink.CONNECTED, onClick = {})
            AccountButton(null, AccountLink.CONNECTED, onClick = {})
        }
    }
}
