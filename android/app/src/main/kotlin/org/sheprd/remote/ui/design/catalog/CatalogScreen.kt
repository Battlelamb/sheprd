package org.sheprd.remote.ui.design.catalog

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.ViewList
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Dashboard
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.Extension
import androidx.compose.material.icons.rounded.Forum
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.Palette
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.SmartToy
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.ToggleOn
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import org.sheprd.remote.ui.design.SectionHeader
import org.sheprd.remote.ui.design.SettingsNavRow
import org.sheprd.remote.ui.design.Tokens
import org.sheprd.remote.ui.design.settingsPositionFor

/** The catalog's pages; `id` is what the `catalogPage` intent extra names. */
enum class CatalogPage(val id: String, val title: String, val subtitle: String, val icon: ImageVector) {
    FOUNDATIONS("foundations", "Foundations", "Colors, type, spacing, radii, icon sizes", Icons.Rounded.Palette),
    STATUS("status", "Status and identity", "Agent icons, badges, orbit, rails, pills", Icons.Rounded.SmartToy),
    LISTS("lists", "Lists", "Agent rows, section headers, grouped rows, Library", Icons.AutoMirrored.Rounded.ViewList),
    CONTROLS("controls", "Controls", "Buttons, search, chips, segments, composer", Icons.Rounded.ToggleOn),
    SURFACES("surfaces", "Surfaces and feedback", "Needs-you card, banners, toasts, empty state, sheet, card picker", Icons.Rounded.Layers),
    TERMINAL("terminal", "Terminal", "Key caps, joystick, size pill, pane dots, theme cards", Icons.Rounded.Terminal),
    AGENT_VIEWS("agent-views", "Agent views", "What agents draw in a chat: four looks, every element", Icons.Rounded.Extension),
    SPECIMEN_HOME("specimen-home", "Specimen · Home", "A Home screen from catalog parts", Icons.Rounded.Home),
    SPECIMEN_SETTINGS("specimen-settings", "Specimen · Settings", "A Settings screen from catalog parts", Icons.Rounded.Settings),
    SPECIMEN_CHAT("specimen-chat", "Specimen · Chat", "A chat waiting on a question", Icons.Rounded.Forum),
    SPECIMEN_CREATE("specimen-create", "Specimen · New workspace", "A creation sheet", Icons.Rounded.Edit),
    ;

    companion object {
        fun fromId(id: String?): CatalogPage? = entries.firstOrNull { it.id == id }
    }
}

/**
 * The Design Catalog: every design component in every state, and specimen
 * screens built only from them (docs/mobile-design-system.md). Debug builds
 * open it from Settings or with the `catalog` intent extra. It follows the
 * user's appearance, font and text size like the rest of the app.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CatalogScreen(initialPage: CatalogPage?, onClose: () -> Unit) {
    var page by rememberSaveable { mutableStateOf(initialPage) }
    BackHandler { if (page != null) page = null else onClose() }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(page?.title ?: "Design Catalog", fontWeight = FontWeight.SemiBold) },
                navigationIcon = {
                    IconButton(onClick = { if (page != null) page = null else onClose() }) {
                        Icon(
                            if (page != null) Icons.AutoMirrored.Rounded.ArrowBack else Icons.Rounded.Close,
                            contentDescription = if (page != null) "Back" else "Close",
                        )
                    }
                },
            )
        },
    ) { padding ->
        val shown = page
        if (shown == null) {
            CatalogIndex(PaddingValues(top = padding.calculateTopPadding()), onOpen = { page = it })
        } else {
            Column(
                Modifier
                    .fillMaxSize()
                    .padding(top = padding.calculateTopPadding())
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = Tokens.Space.xl, vertical = Tokens.Space.l),
                verticalArrangement = Arrangement.spacedBy(Tokens.Space.l),
            ) {
                when (shown) {
                    CatalogPage.FOUNDATIONS -> FoundationsPage()
                    CatalogPage.STATUS -> StatusPage()
                    CatalogPage.LISTS -> ListsPage()
                    CatalogPage.CONTROLS -> ControlsPage()
                    CatalogPage.SURFACES -> SurfacesPage()
                    CatalogPage.TERMINAL -> TerminalPartsPage()
                    CatalogPage.AGENT_VIEWS -> AgentViewsPage()
                    CatalogPage.SPECIMEN_HOME -> SpecimenHome()
                    CatalogPage.SPECIMEN_SETTINGS -> SpecimenSettings()
                    CatalogPage.SPECIMEN_CHAT -> SpecimenChat()
                    CatalogPage.SPECIMEN_CREATE -> SpecimenCreate()
                }
            }
        }
    }
}

@Composable
private fun CatalogIndex(padding: PaddingValues, onOpen: (CatalogPage) -> Unit) {
    val pages = CatalogPage.entries
    LazyColumn(
        modifier = Modifier.fillMaxSize().padding(padding),
        contentPadding = PaddingValues(Tokens.Space.xl),
        verticalArrangement = Arrangement.spacedBy(Tokens.Space.xxs),
    ) {
        itemsIndexed(pages, key = { _, p -> p.id }) { index, p ->
            SettingsNavRow(
                icon = p.icon,
                tint = MaterialTheme.colorScheme.primary,
                title = p.title,
                subtitle = p.subtitle,
                position = settingsPositionFor(index, pages.size),
                onClick = { onOpen(p) },
            )
        }
    }
}

/** A titled block on a catalog page: a muted header, then the samples. */
@Composable
internal fun CatalogSection(title: String, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(Tokens.Space.m)) {
        SectionHeader(title)
        content()
    }
}

/** A one-line caption naming the sample beside or above it. */
@Composable
internal fun CatalogCaption(text: String) {
    Text(text, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** Keeps the dashboard glyph referenced for the debug Settings entry. */
internal val CatalogIcon: ImageVector = Icons.Rounded.Dashboard
