package org.sheprd.remote.ui.settings

import android.app.Application
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.sheprd.model.AppAppearance
import org.sheprd.model.DemoData
import org.sheprd.model.LoadHistory
import org.sheprd.model.UsageRange
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.ui.chat.component.composeRule
import org.sheprd.remote.ui.chat.component.declared
import org.sheprd.remote.ui.chat.component.shoot
import org.sheprd.remote.ui.theme.SheprdTheme

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h890dp-xhdpi")
class MachinesPageTests {
    private val compose = composeRule()

    @get:Rule
    val rules = compose.declared()

    @Test fun heatmapsDistinguishBusyMachinesFromIdleOnes() {
        compose.setContent {
            SheprdTheme(appearance = AppAppearance.DARK) {
                Surface(Modifier.fillMaxSize()) {
                    MachinesPage(DemoData.computers.map { MachineState(it) }, demo = true) { device, range ->
                        Result.success(LoadHistory.demo(range, device == DemoData.studio.device, 1_800_000_000_000L))
                    }
                }
            }
        }
        compose.onNodeWithText("Heatmap").assertIsSelected()
        compose.shoot("machines")
        compose.onNodeWithText("Consider more RAM", substring = true).assertIsDisplayed()
        compose.onNodeWithText("Room to grow", substring = true).assertIsDisplayed()
        compose.onNodeWithText("Lines").performClick().assertIsSelected()
        compose.onNodeWithText("24h").performClick().assertIsSelected()
        compose.onNodeWithText("Consider more RAM", substring = true).assertIsDisplayed()
        compose.onNodeWithText("Bars").performClick().assertIsSelected()
    }
}
