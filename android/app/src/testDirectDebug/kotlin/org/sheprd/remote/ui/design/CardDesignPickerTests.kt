package org.sheprd.remote.ui.design

import android.app.Application
import android.content.ClipboardManager
import android.content.ContentUris
import android.provider.MediaStore
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.AppAppearance
import org.sheprd.model.CostCardDesign
import org.sheprd.model.YouCardDesign
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared
import org.sheprd.remote.ui.chat.component.shoot
import org.sheprd.remote.ui.settings.demoCostCard
import org.sheprd.remote.ui.settings.demoYouCard
import org.sheprd.remote.ui.settings.exportCardImage
import org.sheprd.remote.ui.settings.option
import org.sheprd.remote.ui.settings.previewOf
import org.sheprd.remote.ui.theme.SheprdTheme
import java.io.ByteArrayOutputStream

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h584dp-xhdpi")
class CardDesignPickerTests {
    private val compose = composeRule()

    @get:Rule
    val rules = compose.declared()

    @Test
    fun allYouDesignsAreVisibleBeforeChoosingOne() {
        val options = YouCardDesign.entries.map { it.option() }
        checkPicker(options, AppAppearance.DARK, "Your last 30d on your computers") { demoYouCard(compose.activity, YouCardDesign.of(it.id)!!) }
    }

    @Test
    @Config(qualifiers = "w320dp-h592dp-xhdpi")
    fun allCostDesignsFitOnANarrowPhone() {
        checkPicker(CostCardDesign.entries.map { it.option() }, AppAppearance.LIGHT, "Your last 30d of tokens on your computers") {
            demoCostCard(compose.activity, CostCardDesign.of(it.id)!!)
        }
    }

    @Test
    fun clipboardUriHoldsTheOriginalStoryPng() {
        val context = compose.activity
        val png = runBlocking {
            val bytes = demoYouCard(context, YouCardDesign.STORY)
            exportCardImage(context, bytes, "story.png", CardImageAction.COPY)
            bytes
        }
        val clip = context.getSystemService(ClipboardManager::class.java)!!.primaryClip!!
        val uri = clip.getItemAt(0).uri!!
        assertEquals("image/png", context.contentResolver.getType(uri))
        assertArrayEquals(png, context.contentResolver.openInputStream(uri)!!.use { it.readBytes() })
    }

    @Test
    fun savePublishesTheOriginalPngInPictures() {
        val context = compose.activity
        val resolver = shadowOf(context.contentResolver)
        val output = ByteArrayOutputStream()
        val uri = ContentUris.withAppendedId(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, 1)
        resolver.registerOutputStreamSupplier(uri) { output }
        val png = runBlocking {
            val bytes = demoCostCard(context, CostCardDesign.GRID)
            assertEquals("Saved to Pictures/Sheprd", exportCardImage(context, bytes, "grid.png", CardImageAction.SAVE))
            bytes
        }
        val values = resolver.insertStatements.last().contentValues
        assertEquals(uri, resolver.updateStatements.last().uri)
        assertEquals("Pictures/Sheprd", values.getAsString(MediaStore.MediaColumns.RELATIVE_PATH))
        assertEquals("image/png", values.getAsString(MediaStore.MediaColumns.MIME_TYPE))
        assertArrayEquals(png, output.toByteArray())
    }

    private fun checkPicker(
        options: List<CardDesignOption>,
        appearance: AppAppearance,
        subtitle: String,
        read: suspend (CardDesignOption) -> ByteArray,
    ) {
        val previews = runBlocking { options.associateWith { CardPreview.Ready(previewOf(read(it))!!) } }
        var selected by mutableStateOf("grid")
        val requested = mutableListOf<String>()
        val exports = mutableListOf<Pair<CardImageAction, String>>()
        val shared = mutableListOf<String>()
        compose.setContent {
            SheprdTheme(appearance = appearance) {
                Surface(Modifier.fillMaxSize()) {
                    Column(Modifier.padding(vertical = Tokens.Space.xl), verticalArrangement = Arrangement.spacedBy(Tokens.Space.xl)) {
                        CardDesignPickerHeader("Share on X", subtitle)
                        CardDesignPicker(
                            options = options,
                            selectedId = selected,
                            onSelect = { selected = it },
                            preview = previews::getValue,
                            onPreviewNeeded = { requested += it.id },
                            onExport = { exports += it to selected; "Done" },
                            onShare = { shared += selected },
                        )
                    }
                }
            }
        }
        compose.shoot("picker-${appearance.name.lowercase()}")
        options.forEach { compose.onNodeWithText(it.name).assertIsDisplayed() }
        compose.onNodeWithText("Grid").assertIsSelected()
        if (options.any { it.video }) {
            compose.onNodeWithText("Replay").performClick().assertIsSelected()
            compose.onNodeWithText("Save Video").assertIsDisplayed()
            compose.onNodeWithText("Copy Cover").assertIsDisplayed()
            compose.onNodeWithText("Share Video").assertIsDisplayed()
            compose.shoot("replay-picker")
            compose.onNodeWithText("Square").performClick().assertIsSelected()
            compose.onNodeWithText("Grid").performClick()
        }
        compose.onNodeWithText("Copy Image").assertIsDisplayed().performClick()
        compose.onNodeWithText("Story").performClick().assertIsSelected()
        compose.onNodeWithText("Save Image").assertIsDisplayed().performClick()
        compose.waitForIdle()
        assertEquals(listOf(CardImageAction.COPY to "grid", CardImageAction.SAVE to "story"), exports)
        assertEquals(emptyList<String>(), shared)
        compose.onNodeWithText("Share").assertIsDisplayed().performClick()
        assertEquals(listOf("story"), shared)
        assertEquals("grid", requested.first())
        assertEquals(options.map { it.id }.sorted(), requested.sorted())
    }
}
