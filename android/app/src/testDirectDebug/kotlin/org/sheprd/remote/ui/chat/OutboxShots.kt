package org.sheprd.remote.ui.chat

import android.app.Application
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.AppAppearance
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared
import org.sheprd.remote.ui.chat.component.shoot
import org.sheprd.remote.ui.design.ComposerAction
import org.sheprd.remote.ui.design.ComposerBar
import org.sheprd.remote.ui.design.ComposerButton
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.theme.SheprdTheme
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h720dp-xhdpi")
class OutboxShots {
    private val compose = composeRule()
    @get:Rule val rules = compose.declared()

    @Test
    fun savedRowsStaySeparateFromTheComposer() {
        var shown by mutableStateOf(false)
        var edits = 0
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                Column(
                    Modifier.background(MaterialTheme.colorScheme.background).fillMaxWidth().padding(Tokens.Space.l),
                    verticalArrangement = Arrangement.spacedBy(Tokens.Space.m),
                ) {
                    if (shown) {
                        androidx.compose.material3.Text("On this phone · 2", style = MaterialTheme.typography.titleMedium)
                        OutboxRow(1, "Label both trailheads.", 1, true, {}, {})
                        OutboxRow(2, "Shorten the labels.", 0, false, { edits++ }, {})
                    }
                    ComposerBar("A separate draft", {}, "Message Codex", action = ComposerAction.SEND,
                        onAction = {}, attach = { ComposerButton(Icons.Rounded.Add, "Attach", onClick = {}) })
                }
            }
        }
        compose.shoot("android-before")
        shown = true
        compose.waitForIdle()
        compose.shoot("android-after")
        compose.onNodeWithText("Edit").performClick()
        assertEquals(1, edits)
        compose.onNodeWithText("A separate draft").assertExists()
    }
}
