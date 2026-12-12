package org.sheprd.remote.ui.design

import android.app.Application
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
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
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
import org.sheprd.remote.ui.settings.option
import org.sheprd.remote.ui.settings.previewOf
import org.sheprd.remote.ui.theme.SheprdTheme

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h520dp-xhdpi")
class CardDesignPickerTests {
    private val compose = composeRule()

    @get:Rule
    val rules = compose.declared()

    @Test
    fun allYouDesignsAreVisibleBeforeChoosingOne() {
        val options = YouCardDesign.entries.map { CardDesignOption(it.wire, it.label, it.blurb, it.aspectRatio) }
        checkPicker(options, AppAppearance.DARK, "Your last 30d on your computers") { demoYouCard(compose.activity, YouCardDesign.of(it.id)!!) }
    }

    @Test
    @Config(qualifiers = "w320dp-h528dp-xhdpi")
    fun allCostDesignsFitOnANarrowPhone() {
        checkPicker(CostCardDesign.entries.map { it.option() }, AppAppearance.LIGHT, "Your last 30d of tokens on your computers") {
            demoCostCard(compose.activity, CostCardDesign.of(it.id)!!)
        }
    }

    private fun checkPicker(
        options: List<CardDesignOption>,
        appearance: AppAppearance,
        subtitle: String,
        read: suspend (CardDesignOption) -> ByteArray,
    ) {
        val previews = runBlocking { options.associateWith { CardPreview.Ready(previewOf(read(it))!!) } }
        var selected by mutableStateOf(options.last().id)
        val requested = mutableListOf<String>()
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
                            onShare = { shared += selected },
                        )
                    }
                }
            }
        }
        compose.shoot("picker-${appearance.name.lowercase()}")
        options.forEach { compose.onNodeWithText(it.name).assertIsDisplayed() }
        compose.onNodeWithText(options.last().name).assertIsSelected()
        compose.onNodeWithText("Story").performClick().assertIsSelected()
        assertEquals(emptyList<String>(), shared)
        compose.onNodeWithText("Share").assertIsDisplayed().performClick()
        assertEquals(listOf("story"), shared)
        assertEquals(options.last().id, requested.first())
        assertEquals(options.map { it.id }.sorted(), requested.sorted())
    }
}
