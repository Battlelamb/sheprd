package org.sheprd.remote.data

import java.io.Closeable
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.sheprd.model.SharedFileLink

/** Downloaded copies share one allowance, whether opened from chat or the Library. */
internal class MobileCache(
    root: File,
    private val scope: CoroutineScope,
    private val downloadLimit: Long = 64L * 1024 * 1024,
    private val previewLimit: Long = 12L * 1024 * 1024,
) {
    val lists = File(root, "sheprd_cache")
    val library = File(lists, "library")
    val files = File(library, "files")
    val thumbs = File(library, "thumbs")
    val shared = File(root, "shared")
    private val active = ConcurrentHashMap<File, Int>()
    private val clearOnRelease = ConcurrentHashMap.newKeySet<File>()
    private val requests = Channel<Unit>(Channel.CONFLATED)

    init {
        // Sweep old versions' downloads even if the person never opens the Library again.
        scope.launch {
            trim()
            for (request in requests) {
                delay(250) // Batch previews loaded together while scrolling.
                trim()
            }
        }
    }

    fun changed() {
        requests.trySend(Unit)
    }

    /** Pin a download through its use, including the network client's staging file.
     * A FileProvider recipient may open its URI after our sheet has closed. */
    fun hold(file: File, handoff: Boolean): Closeable {
        val paths = listOf(file, File(file.parentFile, "${file.name}.part"))
        paths.forEach { active.merge(it, 1, Int::plus) }
        return Closeable {
            scope.launch {
                if (handoff) delay(120_000)
                paths.forEach { path ->
                    active.computeIfPresent(path) { _, count -> (count - 1).takeIf { it > 0 } }
                }
                changed()
            }
        }
    }

    // The shared folder also holds clipboard images and exported videos with their own lifetimes.
    private fun sharedDownloads() = shared.listFiles().orEmpty().asSequence().filter { file ->
        val link = "sheprd://file/${file.name}"
        file.isFile && (SharedFileLink.parse(link) != null ||
            (link.endsWith(".part") && SharedFileLink.parse(link.removeSuffix(".part")) != null))
    }

    private fun downloads() = files.walkTopDown().filter { it.isFile } + sharedDownloads()

    private fun remove(file: File, clearing: Boolean = false) {
        active.compute(file) { _, users ->
            if (users != null) {
                if (clearing) clearOnRelease.add(file)
            } else {
                clearOnRelease.remove(file)
                if (file.delete() && file.parentFile?.parentFile == files) {
                    file.parentFile?.delete() // Only succeeds for an empty item directory.
                }
            }
            users
        }
    }

    private fun trim() {
        clearOnRelease.toList().forEach { remove(it) }
        prune(downloads(), downloadLimit)
        prune(thumbs.listFiles().orEmpty().asSequence().filter { it.isFile }, previewLimit)
    }

    private fun prune(copies: Sequence<File>, limit: Long) {
        var remaining = limit
        for ((file, _) in copies.map { it to it.lastModified() }.sortedByDescending { it.second }) {
            val size = file.length()
            if (size <= remaining) remaining -= size else remove(file)
        }
    }

    data class Size(val downloads: Long, val previews: Long, val lists: Long) {
        val total get() = downloads + previews + lists
    }

    fun size() = Size(
        downloads().sumOf { it.length() },
        thumbs.listFiles().orEmpty().sumOf { it.length() },
        lists.walkTopDown().onEnter { it != files && it != thumbs }.filter { it.isFile }.sumOf { it.length() },
    )

    fun clear() {
        lists.walkTopDown().filter { it.isFile }.forEach { remove(it, clearing = true) }
        sharedDownloads().forEach { remove(it, clearing = true) }
    }
}
