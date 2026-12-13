package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatVideoTests {
    @Test
    fun filesAndSignedWebVideos() {
        assertTrue(VideoSource.isFile("folder/screen capture.M4V"))
        assertFalse(VideoSource.isFile("folder.mp4/notes.txt"))
        assertTrue(VideoSource.isStream("https://example.org/clip.MP4?token=value#t=4"))
        assertTrue(VideoSource.isStream("https://example.org/live.m3u8"))
        for (url in listOf("file:///a.mov", "https://user@host/a.mp4", "https://host/watch?file=a.mp4", "https://host/video")) {
            assertFalse(VideoSource.isStream(url))
        }
    }

    @Test
    fun desktopCardInExistingReply() {
        val blocks = MarkdownBlock.parse("[Sheprd-Wiggle.mp4](</Users/me/Movies/Sheprd-Wiggle.mp4>)\n\nA silent loop.")
        assertEquals("Sheprd-Wiggle.mp4", blocks.mapNotNull(ChatVideo::from).single().name)
        assertEquals("movie.MOV", ChatVideo.from(MarkdownBlock.Paragraph("[watch](/tmp/movie.MOV)"))?.name)
        for (text in listOf(
            "[web](https://example.org/a.mp4)", "[share](//host/a.mov)", "[doc](/a.pdf)",
            "[a](/a.mp4) and [b](/b.mp4)", "![image](/a.mp4)", "~~~\n[a](/a.mp4)\n~~~",
        )) assertTrue(MarkdownBlock.parse(text).mapNotNull(ChatVideo::from).isEmpty())
    }

    @Test
    fun lookupRequiresExactComputerPathAndEntry() {
        val video = requireNotNull(ChatVideo.from(MarkdownBlock.Paragraph("[demo](</tmp/a clip.mp4>)")))
        assertEquals(LibraryQuery(LibraryKind.MEDIA, LibraryAuthor.AGENT, words = "a clip.mp4"), video.query)
        val page = LibraryListing.decode(
            """{"here":{"id":"h","label":"Mac"},"items":[
              {"id":"07e1c5d1-fbf4-5408-a41e-c08ed978d184","kind":"media","author":"agent","at":1,
               "host":{"id":"h","label":"Mac"},"entry":139,"name":"a clip.mp4","path":"/tmp/a clip.mp4","mime":"video/mp4"}
            ]}""",
        )
        val item = page.items.single()
        assertEquals(item, video.item(page, 139))
        assertNull(video.item(page, 140))
        assertNull(video.item(page.copy(items = listOf(item.copy(path = "/other/a clip.mp4"))), 139))
        assertNull(video.item(page.copy(items = listOf(item, item)), 139))
        assertNull(video.item(page.copy(here = LibraryHost("different", "Mac")), 139))
    }
}
