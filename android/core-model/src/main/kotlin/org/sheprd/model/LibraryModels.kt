package org.sheprd.model

import java.net.URI
import java.net.URLEncoder
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull

/** What a Library item is. Matches `sheprd_library::Kind`. */
@Serializable
enum class LibraryKind(val wire: String, val label: String) {
    MEDIA("media", "Media"),
    MOCKUP("mockup", "Mockups"),
    FILE("file", "Files"),
    LINK("link", "Links");

    companion object {
        fun fromWire(raw: String?): LibraryKind? = entries.firstOrNull { it.wire == raw }
    }
}

@Serializable
enum class LibraryAuthor(val wire: String) {
    USER("user"),
    AGENT("agent");

    companion object {
        fun fromWire(raw: String?): LibraryAuthor? = entries.firstOrNull { it.wire == raw }
    }
}

/** The computer an item was sent on. */
@Serializable
data class LibraryHost(val id: String, val label: String)

/** Where a page of a computer's library ended: the next one holds only older items. */
@Serializable
data class LibraryCursor(val at: Long, val id: String) : Comparable<LibraryCursor> {
    override fun compareTo(other: LibraryCursor): Int = compareValuesBy(this, other, { it.at }, { it.id })
}

/** One thing sent or received in a chat. */
@Serializable
data class LibraryItem(
    val id: String,
    val kind: LibraryKind,
    val author: LibraryAuthor,
    /** When it was sent (Unix milliseconds). */
    val at: Long,
    val title: String? = null,
    val detail: String? = null,
    val url: String? = null,
    val name: String? = null,
    val mime: String? = null,
    val size: Long? = null,
    /** Grows each time its own computer changes it: the higher of two copies is the newer. */
    val version: Long = 0,
    /** Whether its own computer still keeps a copy of it. */
    val kept: Boolean = false,
    val hasThumb: Boolean = false,
    val host: LibraryHost,
    val agent: String = "",
    /** The title of the chat it was sent in. */
    val chat: String = "",
    val pane: String? = null,
    val repository: String? = null,
    /** How many times a link was sent. */
    val shared: Int = 1,
    internal val path: String? = null,
    internal val entry: Long? = null,
) {
    val cursor: LibraryCursor get() = LibraryCursor(at, id)

    /** What to call it: its caption, else its file name, else the site it is on. */
    val label: String
        get() = listOf(title, name, url?.let(::webHost)).firstOrNull { !it.isNullOrBlank() } ?: when (kind) {
            LibraryKind.MEDIA -> if (isVideo) "Video" else "Picture"
            LibraryKind.MOCKUP -> "Live page"
            LibraryKind.FILE -> "File"
            LibraryKind.LINK -> "Link"
        }

    val isVideo: Boolean get() = mime?.startsWith("video/") == true

    /** The file's type in a few capitals, such as "PDF", for a tile that has no preview. */
    val extension: String?
        get() = name?.substringAfterLast('.', "")
            ?.takeIf { it.length in 1..4 && it.all(Char::isLetterOrDigit) }
            ?.uppercase()

    /** The name to save its file under: its own, kept to characters every file system takes, with the extension its type has when it has no name. */
    val fileName: String
        get() {
            val safe = name.orEmpty().map { if (it.isLetterOrDigit() || it in "._- ()") it else '_' }.joinToString("").trim().trimStart('.').takeLast(80)
            if (safe.isNotEmpty()) return safe
            return when (mime) {
                "image/gif" -> "picture.gif"
                "image/jpeg" -> "picture.jpg"
                "image/png" -> "picture.png"
                "image/webp" -> "picture.webp"
                "text/html" -> "page.html"
                else -> kind.wire
            }
        }

    /** A file was kept once and has been purged since; a link never had one. */
    val purged: Boolean get() = kind != LibraryKind.LINK && !kept

    companion object {
        private val uuid = Regex("[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}")

        /** The item [element] describes, or null for one this build cannot show: an unknown kind, or an unsafe id or address. */
        fun decode(element: JsonElement): LibraryItem? {
            val json = element as? JsonObject ?: return null
            val cursor = cursor(json) ?: return null
            val kind = LibraryKind.fromWire(json.text("kind")) ?: return null
            val url = json.text("url")?.takeIf(::isWebAddress)
            if (kind == LibraryKind.LINK && url == null) return null
            val host = json["host"] as? JsonObject
            return LibraryItem(
                id = cursor.id,
                kind = kind,
                author = LibraryAuthor.fromWire(json.text("author")) ?: LibraryAuthor.AGENT,
                at = cursor.at,
                title = json.text("title"),
                detail = json.text("detail"),
                url = url,
                name = json.text("name"),
                mime = json.text("mime"),
                size = json.primitive("size")?.longOrNull,
                version = json.primitive("version")?.longOrNull ?: 0,
                kept = json.primitive("kept")?.booleanOrNull ?: false,
                hasThumb = json.primitive("has_thumb")?.booleanOrNull ?: false,
                host = LibraryHost(host?.text("id").orEmpty(), host?.text("label").orEmpty()),
                agent = json.text("agent").orEmpty(),
                chat = json.text("chat").orEmpty(),
                pane = json.text("pane"),
                repository = json.text("repository"),
                path = json.text("path"),
                entry = json.primitive("entry")?.longOrNull,
                shared = json.primitive("shared")?.intOrNull ?: 1,
            )
        }

        /** The item's place in its computer's order, even for one that cannot be shown. */
        internal fun cursor(element: JsonElement): LibraryCursor? {
            val json = element as? JsonObject ?: return null
            val id = json.text("id")?.takeIf(uuid::matches) ?: return null
            val at = json.primitive("at")?.longOrNull ?: return null
            return LibraryCursor(at, id.lowercase())
        }

        private fun isWebAddress(url: String): Boolean =
            url.startsWith("https://", ignoreCase = true) || url.startsWith("http://", ignoreCase = true)
    }
}

/** The address as a row shows it: without its scheme, `www.`, or a closing slash. */
fun shortWebAddress(url: String): String =
    url.replaceFirst(Regex("^https?://(www\\.)?", RegexOption.IGNORE_CASE), "").removeSuffix("/")

/** The site an address is on, or the address itself when it has none. */
fun webHost(url: String): String =
    runCatching { URI(url).host }.getOrNull()?.removePrefix("www.") ?: shortWebAddress(url)

@Serializable
data class LibraryCounts(val media: Int = 0, val mockup: Int = 0, val file: Int = 0, val link: Int = 0) {
    fun of(kind: LibraryKind): Int = when (kind) {
        LibraryKind.MEDIA -> media
        LibraryKind.MOCKUP -> mockup
        LibraryKind.FILE -> file
        LibraryKind.LINK -> link
    }
}

/** Copies a purge removed, or would. */
@Serializable
data class LibraryPurged(val files: Long = 0, val bytes: Long = 0) {
    operator fun plus(other: LibraryPurged) = LibraryPurged(files + other.files, bytes + other.bytes)
}

/** One page of a computer's library: `GET /api/v2/library`. */
@Serializable
data class LibraryListing(
    val items: List<LibraryItem> = emptyList(),
    /** Whether older items match. */
    val more: Boolean = false,
    /** The last item of the page, kept even when this build cannot show that item. */
    val end: LibraryCursor? = null,
    val counts: LibraryCounts = LibraryCounts(),
    val hosts: List<LibraryHost> = emptyList(),
    val repositories: List<String> = emptyList(),
    /** The computer that answered, as its own items name it; null before it recorded anything, or from an older Sheprd. */
    val here: LibraryHost? = null,
) {
    companion object {
        /** Reads a computer's answer, leaving out what this build does not know. */
        fun decode(text: String): LibraryListing {
            val json = SheprdJson.parseToJsonElement(text) as? JsonObject ?: return LibraryListing()
            val raw = (json["items"] as? JsonArray).orEmpty()
            val end = raw.asReversed().firstNotNullOfOrNull(LibraryItem::cursor)
            return LibraryListing(
                items = raw.mapNotNull(LibraryItem::decode),
                // Without a place to go on from, there is no next page to ask for.
                more = end != null && json.primitive("more")?.booleanOrNull == true,
                end = end,
                counts = (json["counts"] as? JsonObject)?.let { counts ->
                    fun of(kind: LibraryKind) = counts.primitive(kind.wire)?.intOrNull ?: 0
                    LibraryCounts(of(LibraryKind.MEDIA), of(LibraryKind.MOCKUP), of(LibraryKind.FILE), of(LibraryKind.LINK))
                } ?: LibraryCounts(),
                hosts = (json["hosts"] as? JsonArray).orEmpty().mapNotNull(::host),
                repositories = (json["repositories"] as? JsonArray).orEmpty()
                    .mapNotNull { (it as? JsonPrimitive)?.contentOrNull },
                here = json["here"]?.let(::host),
            )
        }

        private fun host(element: JsonElement): LibraryHost? {
            val host = element as? JsonObject ?: return null
            val id = host.text("id") ?: return null
            return LibraryHost(id, host.text("label") ?: id)
        }
    }
}

/** The most characters searched for: under the 512 bytes a computer takes, whatever the script. */
private const val MAX_WORDS = 120

/** Which items to list. */
@Serializable
data class LibraryQuery(
    val kind: LibraryKind? = null,
    val author: LibraryAuthor? = null,
    /** A [LibraryHost.id]. */
    val host: String? = null,
    val repository: String? = null,
    val words: String = "",
) {
    /** Whether the filter menu narrows the list; the kind and the words show on their own. */
    val filtered: Boolean get() = author != null || host != null || repository != null

    /** Whether a cached first page answers it as the computer would. */
    val cacheable: Boolean get() = !filtered && words.isBlank()

    /** The request's query string, for the page after [before]. */
    fun parameters(before: LibraryCursor?, limit: Int): String = buildList {
        kind?.let { add("kind" to it.wire) }
        author?.let { add("author" to it.wire) }
        host?.let { add("host" to it) }
        repository?.let { add("repository" to it) }
        words.trim().takeIf { it.isNotEmpty() }?.let { add("q" to it.take(MAX_WORDS)) }
        before?.let {
            add("before" to it.at.toString())
            add("before_id" to it.id)
        }
        add("limit" to limit.toString())
    }.joinToString("&") { (name, value) -> "$name=${URLEncoder.encode(value, "UTF-8").replace("+", "%20")}" }

    /** Whether [item] matches, for the pages kept on the phone and the demo. */
    fun matches(item: LibraryItem): Boolean {
        if (kind != null && item.kind != kind) return false
        if (author != null && item.author != author) return false
        if (host != null && item.host.id != host) return false
        if (repository != null && item.repository != repository) return false
        val wanted = words.lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
        if (wanted.isEmpty()) return true
        val text = listOfNotNull(item.title, item.detail, item.url, item.name, item.chat).joinToString("\n").lowercase()
        return wanted.all { it in text }
    }
}

private fun JsonObject.primitive(key: String): JsonPrimitive? = this[key] as? JsonPrimitive

private fun JsonObject.text(key: String): String? = primitive(key)?.contentOrNull?.takeIf { it.isNotBlank() }
