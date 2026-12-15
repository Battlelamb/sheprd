package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TextFileTests {
    @Test
    fun recognizesTextProseStructuredAndSourceFiles() {
        for (name in listOf(
            "Agents-report.txt",
            "NOTES.TXT",
            "docs/report.md",
            "summary.markdown",
            "output.log",
            "metrics.csv",
            "config.toml",
            "data.json",
            "patch.diff",
            "Main.kt",
            "viewer.swift",
            "lib.rs",
            "script.py",
            "README",
            "Makefile",
            ".gitignore",
            ".env",
        )) {
            assertTrue(name, TextFile.isTextFile(name))
        }
        for (name in listOf(
            "app.apk",
            "app.ipa",
            "clip.mp4",
            "photo.png",
            "report.pdf",
            "archive.zip",
            "page.html",
            "sheet.xlsx",
            "folder.txt/video.mp4",
            "binary",
            "",
        )) {
            assertFalse(name, TextFile.isTextFile(name))
        }
    }

    @Test
    fun distinguishesProseFromCodeAndStructuredText() {
        assertTrue(TextFile.isProse("Agents-report.txt"))
        assertTrue(TextFile.isProse("README.md"))
        assertTrue(TextFile.isProse("README"))
        assertFalse(TextFile.isProse("output.log"))
        assertFalse(TextFile.isProse("metrics.csv"))
        assertFalse(TextFile.isProse("lib.rs"))
    }

    @Test
    fun decodesUtf8StripsBomNormalizesNewlinesAndRejectsBinaryOrOversized() {
        val bom = byteArrayOf(0xEF.toByte(), 0xBB.toByte(), 0xBF.toByte())
        val payload = bom + "hello\r\nworld\r!".toByteArray(Charsets.UTF_8)
        assertEquals(TextFile.Decoded.Ready("hello\nworld\n!"), TextFile.decode(payload))

        assertEquals(TextFile.Decoded.Binary, TextFile.decode(byteArrayOf(0x41, 0x00, 0x42)))
        assertEquals(TextFile.Decoded.Binary, TextFile.decode(byteArrayOf(0xFF.toByte(), 0xFE.toByte())))
        assertEquals(TextFile.Decoded.TooLarge, TextFile.decode(ByteArray(17) { 'a'.code.toByte() }, maxBytes = 16))
    }

    @Test
    fun enforcesClipboardByteLimitIncludingMultibyteUtf8() {
        assertTrue(TextFile.fitsClipboard("a".repeat(16), maxBytes = 16))
        assertFalse(TextFile.fitsClipboard("a".repeat(17), maxBytes = 16))
        // Each 'é' is 2 UTF-8 bytes: 9 chars = 18 bytes > 16.
        assertTrue(TextFile.fitsClipboard("é".repeat(8), maxBytes = 16))
        assertFalse(TextFile.fitsClipboard("é".repeat(9), maxBytes = 16))
    }
}
