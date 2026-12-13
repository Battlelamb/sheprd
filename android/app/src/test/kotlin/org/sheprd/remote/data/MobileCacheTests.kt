package org.sheprd.remote.data

import java.io.File
import java.io.RandomAccessFile
import java.util.UUID
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

@OptIn(ExperimentalCoroutinesApi::class)
class MobileCacheTests {
    @get:Rule val folder = TemporaryFolder()
    private val shared = "shared/00000000-0000-0000-0000-000000000001-build.apk"
    private val library = "sheprd_cache/library"

    private fun put(path: String, size: Int, age: Long = 0) = File(folder.root, path).apply {
        parentFile!!.mkdirs()
        writeBytes(ByteArray(size))
        check(setLastModified(100_000 - age))
    }

    @Test fun defaultBudgetsTrimAnExisting361MBMixedCache() = runTest {
        // Sparse files reproduce a large upgrade without allocating hundreds of MB in CI.
        repeat(10) { index ->
            val apk = put("shared/${UUID.randomUUID()}-build.apk", 0)
            RandomAccessFile(apk, "rw").use { it.setLength(30_000_000) }
            check(apk.setLastModified(200_000L + index * 1000L))
        }
        val movie = put("$library/files/id/movie", 0)
        RandomAccessFile(movie, "rw").use { it.setLength(45_000_000) }
        check(movie.setLastModified(100_000))
        repeat(400) { put("$library/thumbs/$it.jpg", 40_000) }
        val cache = MobileCache(folder.root, backgroundScope)
        assertEquals(361_000_000L, cache.size().total)
        runCurrent()
        assertEquals(MobileCache.Size(60_000_000, 12_560_000, 0), cache.size())
        assertFalse(movie.exists())
    }

    @Test fun launchTrimsOldChatDownloadsAndLibraryTogether() = runTest {
        val old = put(shared, 6, 2000)
        val recent = put("$library/files/id/image", 5)
        val preview = put("$library/thumbs/old.jpg", 3, 1000)
        put("$library/thumbs/new.jpg", 2)
        put("$library/pages/home.json", 1)
        val cache = MobileCache(folder.root, backgroundScope, downloadLimit = 10, previewLimit = 4)
        runCurrent()
        assertFalse(old.exists())
        assertTrue(recent.exists())
        assertFalse(preview.exists())
        assertEquals(MobileCache.Size(5, 2, 1), cache.size())
    }

    @Test fun anOversizedDownloadSurvivesUntilAllUsersAndTheRecipientAreDone() = runTest {
        val cache = MobileCache(folder.root, backgroundScope, downloadLimit = 4)
        runCurrent()
        val file = File(folder.root, shared)
        val reader = cache.hold(file, handoff = false)
        val recipient = cache.hold(file, handoff = true)
        val partial = put("$shared.part", 30)
        cache.changed()
        advanceTimeBy(500)
        assertTrue(partial.renameTo(file))
        reader.close()
        recipient.close()
        advanceTimeBy(1000)
        assertTrue(file.exists())
        advanceTimeBy(120_000)
        assertFalse(file.exists())
    }

    @Test fun settingsMeasuresAndClearsOnlyManagedFiles() = runTest {
        val cache = MobileCache(folder.root, backgroundScope)
        val paste = put("pasted/draft", 9)
        val export = put("shared/cards/card.png", 8)
        val other = put("shared/other.png", 3)
        val chat = put(shared, 5)
        val copy = put("$library/files/id/movie", 4)
        put("sheprd_cache/homes.json", 2)
        assertEquals(MobileCache.Size(9, 0, 2), cache.size())
        cache.hold(chat, handoff = false).use {
            cache.clear()
            assertTrue(chat.exists())
            assertFalse(copy.parentFile!!.exists())
        }
        advanceTimeBy(500)
        assertEquals(0L, cache.size().total)
        assertTrue(paste.exists() && export.exists() && other.exists())
    }
}
