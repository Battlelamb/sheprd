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
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextReplacement
import java.io.File
import javax.crypto.KeyGenerator
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.rules.TemporaryFolder
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.AppAppearance
import org.sheprd.remote.data.OutboxDisk
import org.sheprd.remote.data.PhoneOutbox
import org.sheprd.remote.ui.chat.component.awaits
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

    @get:Rule val folder = TemporaryFolder()

    @Test
    fun corruptOnlyOutboxOffersRecoveryAndRequiresConfirmation() = runBlocking {
        val bad = File(folder.root, "damaged.msg").apply { writeBytes(byteArrayOf(1)) }
        val key = KeyGenerator.getInstance("AES").generateKey()
        val box = PhoneOutbox(OutboxDisk(folder.root, { key }) {}, this)
        assertEquals(true, box.load())
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) { Column { OutboxRecovery(box) } }
        }
        compose.onNodeWithText("Retry reading").assertExists()
        compose.onNodeWithText("Discard…").performClick()
        compose.onNodeWithText("Delivery may be unknown. Removing them cannot stop", substring = true).assertExists()
        compose.onNodeWithText("Cancel").performClick()
        assertEquals(true, bad.exists())
        compose.onNodeWithText("Discard…").performClick()
        compose.onNodeWithText("Discard unreadable copies").performClick()
        compose.awaits { box.unreadable.value.isEmpty() }
        assertEquals(false, bad.exists())
        compose.onNodeWithText("Discard…").assertDoesNotExist()
    }

    @Test
    fun editingAndFileRemovalLeaveTheCurrentDraftAndSteeringAlone() {
        var edits = 0
        var sends = 0
        var removes = 0
        var removedFile = false
        val row = org.sheprd.model.Queued("a", "Label both trailheads.", editToken = "one")
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.background).padding(Tokens.Space.xl)) {
                    QueuedPromptRow(row, { sends++ }, { removes++ }, { edits++ })
                    QueuedPromptRow(row.copy(id = "b", editToken = null), {}, {})
                    QueuedPromptRow(row.copy(id = "c", steered = true), {}, {}, { edits++ })
                    org.sheprd.remote.ui.design.QuestionFileRow("survey.csv", false, true, true) { removedFile = true }
                    ComposerBar("A separate draft", {}, "Message Claude", action = ComposerAction.SEND,
                        onAction = {}, attach = { ComposerButton(Icons.Rounded.Add, "Attach", onClick = {}) })
                }
            }
        }
        compose.shoot("android-queue-edit")
        compose.onNodeWithText("Edit").performClick()
        assertEquals(1, edits)
        assertEquals(0, sends)
        assertEquals(0, removes)
        compose.onAllNodesWithText("Remove")[2].performClick()
        assertEquals(true, removedFile)
        assertEquals(0, removes)
        val copy = MessageEdit(row.text, emptyList(), row)
        assertEquals(true, copy.matches(row))
        assertEquals(false, copy.matches(row.copy(steered = true)))
        assertEquals(false, copy.matches(row.copy(editToken = "new")))
        assertEquals(false, copy.matches(null))
        compose.onNodeWithText("A separate draft").assertExists()
    }

    @Test
    fun aStaleEditKeepsItsWorkingCopyWithoutSending() {
        val row = org.sheprd.model.Queued("item", "Old message", editToken = "r1")
        val edit = MessageEdit(row.text, emptyList(), row)
        var changed by mutableStateOf(false)
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.LIGHT) {
                MessageEditor(edit, close = { error("Unexpected dismissal") }, conflict = changed) {
                    error("Must not send")
                }
            }
        }
        compose.onNodeWithText("Old message").performTextReplacement("Working copy")
        changed = true
        compose.onNodeWithText("Save").assertDoesNotExist()
        compose.onNodeWithText("Keep for review").performClick()
        assertEquals(true, edit.folded)
        assertEquals("Working copy", edit.text)
        assertEquals("Old message", row.text)
    }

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
