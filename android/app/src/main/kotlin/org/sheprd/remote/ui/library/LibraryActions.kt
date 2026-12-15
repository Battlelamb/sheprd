package org.sheprd.remote.ui.library

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.produceIn
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import org.sheprd.model.LibraryEntry
import org.sheprd.model.LibraryKind
import org.sheprd.model.LibraryPlaces
import org.sheprd.model.LibraryText
import org.sheprd.remote.data.FleetController
import org.sheprd.remote.data.LibraryController
import org.sheprd.remote.data.LibraryFile
import org.sheprd.remote.data.LibraryFiles
import org.sheprd.remote.system.ApkInstallOutcome
import org.sheprd.remote.system.ApkInstaller
import org.sheprd.remote.ui.components.copyLocalFile
import org.sheprd.remote.ui.components.copyText
import org.sheprd.remote.ui.components.openLocalFile
import org.sheprd.remote.ui.components.openWebLink
import org.sheprd.remote.ui.components.saveLocalFile
import org.sheprd.remote.ui.components.shareLocalFile
import org.sheprd.remote.ui.components.shareText

/**
 * What can be done with one opened item. [step] shows from the tap until the
 * work ends, and [note] says how it ended.
 */
@Stable
internal class LibraryActions(
    val entry: LibraryEntry,
    private val fleet: FleetController,
    private val context: Context,
    private val scope: CoroutineScope,
    private val onOpenChat: (LibraryController.OpenChat) -> Unit,
) {
    /** Work in progress, such as "Downloading 2.0 MiB of 8.1 MiB…"; null when idle. */
    var step by mutableStateOf<String?>(null)
        private set
    var note by mutableStateOf<Note?>(null)
        private set

    data class Note(val text: String, val failed: Boolean)

    private val item get() = entry.item
    private val name = item.fileName

    /** An Android app this build may install itself. */
    val installs: Boolean get() = ApkInstaller.canInstallInApp && name.endsWith(".apk", ignoreCase = true)

    fun save() = withFile { file -> "Saved to ${saveLocalFile(context, file, name)}" }

    fun openFile() = withFile(handoff = true) { file -> if (openLocalFile(context, file, name)) null else throw IOException("No app opens this file. Save it instead.") }

    fun copyPicture() = withFile(handoff = true) { file ->
        copyLocalFile(context, file, item.label)
        "Picture copied"
    }

    fun share() {
        val url = item.url
        if (item.kind == LibraryKind.LINK && url != null) shareText(context, url)
        else withFile(handoff = true) { file -> shareLocalFile(context, file, name); null }
    }

    fun openLink() {
        openWebLink(context, item.url ?: return, fleet.settings.value.linkOpening)
    }

    fun copyLink() {
        val url = item.url ?: return
        note = if (copyText(context, "Link", url)) {
            Note("Link copied", failed = false)
        } else {
            Note("Couldn’t copy link", failed = true)
        }
    }

    fun install() {
        if (!ApkInstaller.canRequestInstalls(context)) {
            ApkInstaller.openUnknownSourcesSettings(context)
            note = Note("Allow Sheprd to install apps, then tap Install again.", failed = false)
            return
        }
        withFile { file ->
            step = "Preparing Android's installer…"
            coroutineScope {
                // Listens before the session starts, as a refusal can come at once.
                val outcomes = ApkInstaller.outcomes.produceIn(this)
                val session = ApkInstaller.installApk(context, file)
                step = "Confirm the install in Android's prompt."
                val outcome = outcomes.receiveAsFlow().first { it.sessionId == session && it !is ApkInstallOutcome.PendingConfirmation }
                outcomes.cancel()
                when (outcome) {
                    is ApkInstallOutcome.Failed -> throw IOException(outcome.message)
                    is ApkInstallOutcome.Succeeded -> "Installed $name"
                    else -> "Install cancelled"
                }
            }
        }
    }

    /** Opens the item's chat, or says why it cannot be. */
    fun showInChat() {
        val chat = fleet.library.chat(item)
        if (chat != null) onOpenChat(chat)
        else note = Note(LibraryText.closedChat(item, paired = LibraryPlaces.home(item, fleet.library.places()) != null), failed = false)
    }

    /** Gets the file, then runs [use], whose text is the note; one at a time. */
    private fun withFile(handoff: Boolean = false, use: suspend (File) -> String?) {
        if (step != null) return
        step = LibraryWords.progress(0, 0)
        note = null
        scope.launch {
            try {
                fleet.library.files.withFile(entry, handoff, { read, total -> step = LibraryWords.progress(read, total) }) { result ->
                    note = if (result is LibraryFile.Ready) use(result.file)?.let { Note(it, failed = false) }
                    else LibraryWords.problem(item, result)?.let { Note(it, failed = true) }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                note = Note(e.message ?: "That did not work. Try again.", failed = true)
            } finally {
                step = null
            }
        }
    }
}

@Composable
internal fun rememberLibraryActions(entry: LibraryEntry, fleet: FleetController, onOpenChat: (LibraryController.OpenChat) -> Unit): LibraryActions {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    return remember(entry.id, fleet, context) { LibraryActions(entry, fleet, context, scope, onOpenChat) }
}
