package org.sheprd.remote.data

import java.io.File
import java.security.MessageDigest
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.serialization.KSerializer
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.JsonTransformingSerializer
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.modules.SerializersModule
import kotlinx.serialization.modules.polymorphic
import kotlinx.serialization.modules.subclass
import org.sheprd.model.Base64Url
import org.sheprd.model.ChatSnapshot
import org.sheprd.model.EntryKind
import org.sheprd.model.OptionKind
import org.sheprd.model.PaneKey
import org.sheprd.model.SheprdJson
import org.sheprd.model.ToolContent
import org.sheprd.model.TranscriptStatus

/** Recent previews are available synchronously. Only the IO scope touches transcript data on disk. */
internal class ChatCache(private val root: File, private val scope: CoroutineScope) {
    private val recent = linkedMapOf<PaneKey, ChatSnapshot>()

    @Synchronized
    fun peek(key: PaneKey): ChatSnapshot? = recent[key]

    @Synchronized
    fun save(state: ChatViewState) {
        val transcript = state.transcript ?: return
        if (state.stale) return
        val key = state.key
        // Sign-in prompts can contain one-time codes. Never restore them or a live connection.
        val snapshot = ChatSnapshot(key.pane, state.cursor.takeIf { transcript.auth == null }, false, transcript.copy(auth = null))
        recent.remove(key)
        recent[key] = snapshot
        if (recent.size > 4) recent.remove(recent.keys.first())
        scope.launch {
            runCatching {
                if (peek(key) !== snapshot) return@launch
                val entries = snapshot.transcript.entries
                val compact = if (entries.size <= 200) snapshot else snapshot.copy(
                    transcript = snapshot.transcript.copy(entries = entries.takeLast(200), truncated = true),
                )
                val bytes = cacheJson.encodeToString(ChatSnapshot.serializer(), compact).toByteArray()
                val file = file(key)
                if (bytes.size > MAX_FILE) {
                    synchronized(this@ChatCache) { if (recent[key] === snapshot) file.delete() }
                    return@launch
                }
                root.mkdirs()
                val temp = File.createTempFile("chat", ".part", root)
                try {
                    temp.writeBytes(bytes)
                    synchronized(this@ChatCache) {
                        // A newer save, unpair or cache clear wins even during a slow write.
                        if (recent[key] === snapshot) temp.renameTo(file)
                    }
                } finally {
                    temp.delete()
                }
                var remaining = 32L * 1024 * 1024
                root.listFiles().orEmpty().filter { it.extension == "json" }
                    .sortedByDescending { it.lastModified() }.forEachIndexed { index, saved ->
                        val size = saved.length()
                        if (index >= 24 || size > remaining) saved.delete() else remaining -= size
                    }
            }
        }
    }

    fun read(key: PaneKey): ChatSnapshot? = runCatching {
        val file = file(key)
        if (file.length() !in 1L..MAX_FILE) return null
        cacheJson.decodeFromString(ChatSnapshot.serializer(), file.readText())
            .takeIf { it.pane == key.pane }
    }.getOrNull()

    @Synchronized
    fun clear() = recent.clear() // MobileCache.clear removes the whole directory's contents.

    @Synchronized
    fun forget(device: String) {
        recent.keys.removeAll { it.device == device }
        scope.launch {
            val prefix = hash(device) + "."
            root.listFiles().orEmpty().filter { it.name.startsWith(prefix) }.forEach { it.delete() }
        }
    }

    private fun file(key: PaneKey) = File(root, "${hash(key.device)}.${hash(key.pane)}.json")
    private fun hash(value: String) = Base64Url.encode(MessageDigest.getInstance("SHA-256").digest(value.toByteArray()))

    private companion object {
        const val MAX_FILE = 4L * 1024 * 1024
    }
}

// The protocol's content serializers choose a subtype by its tag on read, but Kotlin's
// default encoding omits the tag. Supply it for local snapshots without changing the wire.
private fun <T : Any> tagged(serializer: KSerializer<T>, tag: String, field: String = "type") =
    object : JsonTransformingSerializer<T>(serializer) {
        override fun transformSerialize(element: JsonElement) =
            JsonObject(element.jsonObject + (field to JsonPrimitive(tag)))
    }

private val cacheJson = Json(SheprdJson) {
    serializersModule = SerializersModule {
        polymorphic(EntryKind::class) {
            subclass(EntryKind.User::class, tagged(EntryKind.User.serializer(), "user"))
            subclass(EntryKind.Agent::class, tagged(EntryKind.Agent.serializer(), "agent"))
            subclass(EntryKind.Thought::class, tagged(EntryKind.Thought.serializer(), "thought"))
            subclass(EntryKind.Image::class, tagged(EntryKind.Image.serializer(), "image"))
            subclass(EntryKind.ToolEntry::class, tagged(EntryKind.ToolEntry.serializer(), "tool"))
            subclass(EntryKind.TurnEntry::class, tagged(EntryKind.TurnEntry.serializer(), "turn"))
            subclass(EntryKind.NoticeEntry::class, tagged(EntryKind.NoticeEntry.serializer(), "notice"))
        }
        polymorphic(ToolContent::class) {
            subclass(ToolContent.Text::class, tagged(ToolContent.Text.serializer(), "text"))
            subclass(ToolContent.Diff::class, tagged(ToolContent.Diff.serializer(), "diff"))
            subclass(ToolContent.Image::class, tagged(ToolContent.Image.serializer(), "image"))
            subclass(ToolContent.Terminal::class, tagged(ToolContent.Terminal.serializer(), "terminal"))
        }
        polymorphic(OptionKind::class) {
            subclass(OptionKind.Select::class, tagged(OptionKind.Select.serializer(), "select"))
            subclass(OptionKind.Toggle::class, tagged(OptionKind.Toggle.serializer(), "toggle"))
        }
        polymorphic(TranscriptStatus::class) {
            subclass(TranscriptStatus.Starting::class, tagged(TranscriptStatus.Starting.serializer(), "starting", "state"))
            subclass(TranscriptStatus.Idle::class, tagged(TranscriptStatus.Idle.serializer(), "idle", "state"))
            subclass(TranscriptStatus.Working::class, tagged(TranscriptStatus.Working.serializer(), "working", "state"))
            subclass(TranscriptStatus.Exited::class, tagged(TranscriptStatus.Exited.serializer(), "exited", "state"))
            subclass(TranscriptStatus.Failed::class, tagged(TranscriptStatus.Failed.serializer(), "failed", "state"))
        }
    }
}
