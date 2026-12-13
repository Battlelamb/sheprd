package org.sheprd.remote.ui.chat

import android.app.Application
import androidx.compose.material3.Surface
import androidx.compose.ui.test.*
import kotlinx.coroutines.CompletableDeferred
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.*
import org.sheprd.remote.data.ChatViewState
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared
import org.sheprd.remote.ui.chat.component.shoot
import org.sheprd.remote.ui.theme.SheprdTheme

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h800dp-xhdpi")
class ReviewFlowTests {
    private val compose = composeRule()
    @get:Rule val rules = compose.declared()
    private val pane = PaneKey("studio", "review")
    private val session = ReviewSession(pane, "one")
    private val chat = ChatViewState(pane, Transcript(agent = "Codex"), Cursor("one", 4), connected = true)
    private val file = FileDiff("src/upload/retry.ts", lines = listOf(
        DiffLine(DiffLine.Kind.REMOVED, old = 42, text = "throw err"),
        DiffLine(DiffLine.Kind.ADDED, new = 42, text = "catch (err) {"),
        DiffLine(DiffLine.Kind.ADDED, new = 43, text = "  if (tries >= 3) throw err"),
        DiffLine(DiffLine.Kind.ADDED, new = 44, text = "  await wait(500 * 2 ** tries)"),
    ))

    @Test fun quotePreservesTheDraftAndPendingReview() {
        val draft = ChatDraft("Keep  ", listOf(android.net.Uri.parse("content://example/photo")))
        ChatDrafts.update(pane) { draft }
        try {
            session.file = file
            session.path = file.path
            session.scope = ChangeScope.UNCOMMITTED
            val saved = requireNotNull(ReviewComment.select(file, session.source, 1, 1)).copy(text = "Keep this review")
            assertTrue(session.save(saved))
            compose.setContent { SheprdTheme(appearance = AppAppearance.DARK) { Surface { ReviewDiff(session) { true } } } }
            compose.onNodeWithText("throw err").performClick()
            compose.onNodeWithText("Quote").performClick()
            compose.onNodeWithText("Append to draft").performScrollTo().performClick()
            compose.waitForIdle()
            assertEquals(draft.images, ChatDrafts[pane].images)
            assertTrue(ChatDrafts[pane].text.startsWith("Keep  \n\nsrc/upload/retry.ts · Uncommitted"))
            assertTrue(ChatDrafts[pane].text.endsWith("old 42 - throw err"))
            assertEquals(listOf(saved), session.comments)
        } finally {
            ChatDrafts.clear(pane)
        }
    }

    @Test fun imagesStayOrderedAndFailuresDoNotSubmit() {
        val a = requireNotNull(ReviewComment.select(file, "Turn 4", 1, 3)).copy(text = "One", images = listOf(byteArrayOf(1)))
        val b = a.copy(text = "Two", images = listOf(byteArrayOf(2)))
        val notes = listOf(a, b)
        session.comments = notes
        compose.setContent { Surface {} }
        val calls = mutableListOf<ChatCommand>()
        compose.runOnIdle {
            session.send(chat, outboxClear = { true }, checkDestination = {}, upload = {
                if (it.first().toInt() == 2) error("Offline") else "one"
            }) { _, cmd, _ -> calls.add(cmd); null }
        }
        compose.waitForIdle()
        assertTrue(calls.isEmpty())
        assertEquals(notes, session.comments)
        assertTrue(session.error.orEmpty().contains("Offline"))
        var latest = chat
        compose.runOnIdle {
            session.send(chat, outboxClear = { true }, checkDestination = {}, current = { latest }, upload = {
                latest = chat.copy(cursor = Cursor("changed", 1))
                "obsolete"
            }) { _, cmd, _ -> calls.add(cmd); null }
        }
        compose.waitForIdle()
        assertTrue(calls.isEmpty())
        assertEquals(notes, session.comments)
        compose.runOnIdle {
            session.send(chat, outboxClear = { true }, checkDestination = {}, upload = { "id-" + it.first() }) { _, cmd, _ -> calls.add(cmd); null }
        }
        compose.waitForIdle()
        assertEquals(listOf("id-1", "id-2"), (calls.single() as ChatCommand.Prompt).attachments)
        assertTrue(session.comments.isEmpty())
    }

    @Test fun reviewCannotPassAnEarlierPromptOrLoseItsEpoch() {
        val note = requireNotNull(ReviewComment.select(file, "Turn 4", 1, 1))
            .copy(text = "Keep me", images = listOf(byteArrayOf(1)))
        session.comments = listOf(note)
        compose.setContent { Surface {} }
        var uploads = 0
        var clear = false
        var sent: String? = null
        fun send(blockDuringUpload: Boolean) {
            compose.runOnIdle {
                session.send(chat, upload = {
                    uploads++
                    if (blockDuringUpload) clear = false
                    "image"
                }, outboxClear = { clear }, checkDestination = {}) { _, _, epoch ->
                    sent = epoch
                    null
                }
            }
            compose.waitForIdle()
        }
        send(false)
        assertEquals(0, uploads)
        assertNull(sent)
        assertEquals(listOf(note), session.comments)
        clear = true
        send(true)
        assertEquals(1, uploads)
        assertNull(sent)
        assertEquals(listOf(note), session.comments)
        clear = true
        send(false)
        assertEquals("one", sent)
        assertTrue(session.comments.isEmpty())
    }

    @Test fun allTestsHiddenCanBeRevealedWithoutLosingComments() {
        val note = requireNotNull(ReviewComment.select(file, "Turn 4", 1, 1))
            .copy(path = "tests/retry.test.ts", text = "Check retry limits.")
        assertTrue(session.save(note))
        compose.setContent {
            Surface {
                ReviewFilter(session.hideTests, 1, session.comments.size, emptyList(), 1) { session.hideTests = it }
            }
        }
        compose.onNodeWithContentDescription("Hide test files").performClick()
        compose.onNodeWithText("All listed files are test files.").assertExists()
        compose.onNodeWithText("1 hidden · 1 pending").assertExists()
        compose.onNodeWithText("Show all").performClick()
        compose.onNodeWithText("All listed files are test files.").assertDoesNotExist()
        assertEquals(listOf(note), session.comments)
    }

    @Test fun selectionAndComment() {
        session.file = file
        session.path = file.path
        session.scope = ChangeScope.UNCOMMITTED
        compose.setContent { SheprdTheme(appearance = AppAppearance.DARK) { Surface { ReviewDiff(session) } } }
        compose.onNodeWithText("catch (err) {").performClick()
        compose.onNodeWithText("  await wait(500 * 2 ** tries)").performClick()
        compose.onNodeWithText("Lines 42–44").assertExists()
        compose.shoot("review-selection")
        compose.onNodeWithText("Comment").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("Only retry network errors.")
        compose.onNodeWithText("Add comment").performScrollTo().performClick()
        compose.waitForIdle()
        assertEquals("Only retry network errors.", session.comments.single().text)
    }

    @Test fun aFailedSendPreservesReviewAndComposer() {
        val draft = "Update the docs too."
        ChatDrafts.update(pane) { ChatDraft(text = draft) }
        try {
            val a = requireNotNull(ReviewComment.select(file, "Turn 4", 1, 3)).copy(text = "Only retry network errors.")
            val b = a.copy(path = "test.ts", range = "Line 18", code = "18 + expect(calls).toBe(2)", text = "Test the limit.")
            assertTrue(session.save(a))
            assertTrue(session.save(b))
            val reply = CompletableDeferred<String?>()
            val calls = mutableListOf<Pair<PaneKey, ChatCommand>>()
            compose.setContent {
                SheprdTheme(appearance = AppAppearance.DARK) {
                    Surface {
                        ReviewPreview(session, "Retry failed uploads", "Codex", "upload-retry") {
                            session.send(chat, outboxClear = { true }, checkDestination = {}) { key, command, _ -> calls.add(key to command); reply.await() }
                        }
                    }
                }
            }
            compose.shoot("review-preview")
            compose.onNodeWithText("Send to this chat").performClick()
            compose.runOnIdle {
                assertTrue(session.sending)
                session.send(chat, outboxClear = { true }, checkDestination = {}) { _, _, _ -> error("duplicate") }
                reply.complete("Offline")
            }
            compose.waitForIdle()
            assertEquals("Offline", session.error)
            assertEquals(listOf(a, b), session.comments)
            assertEquals(pane, calls.single().first)
            val prompt = (calls.single().second as ChatCommand.Prompt).text
            assertTrue(prompt.contains(a.text) && prompt.contains(b.text) && !prompt.contains(draft))
            compose.runOnIdle {
                session.send(chat.copy(cursor = Cursor("two", 1)), outboxClear = { true }, checkDestination = {}) { _, _, _ -> error("wrong conversation") }
                assertFalse(session.sending)
                session.send(chat, outboxClear = { true }, checkDestination = {}) { _, _, _ -> null }
            }
            compose.waitForIdle()
            assertTrue(session.comments.isEmpty())
            assertEquals(draft, ChatDrafts[pane].text)
        } finally {
            ChatDrafts.clear(pane)
        }
    }
}
