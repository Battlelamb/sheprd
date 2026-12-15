import Foundation
@testable import SheprdRemoteCore
import Testing

struct TextFileTests {
    @Test func recognizesTextProseStructuredAndSourceFiles() {
        for name in [
            "Agents-report.txt", "NOTES.TXT", "docs/report.md", "summary.markdown",
            "output.log", "metrics.csv", "config.toml", "data.json", "patch.diff",
            "Main.kt", "viewer.swift", "lib.rs", "script.py", "README", "Makefile",
            ".gitignore", ".env",
        ] {
            #expect(TextFile.isTextFile(name), "\(name)")
        }
        for name in [
            "app.apk", "app.ipa", "clip.mp4", "photo.png", "report.pdf", "archive.zip",
            "page.html", "sheet.xlsx", "folder.txt/video.mp4", "binary", "",
        ] {
            #expect(!TextFile.isTextFile(name), "\(name)")
        }
    }

    @Test func distinguishesProseFromCodeAndStructuredText() {
        #expect(TextFile.isProse("Agents-report.txt"))
        #expect(TextFile.isProse("README.md"))
        #expect(TextFile.isProse("README"))
        #expect(!TextFile.isProse("output.log"))
        #expect(!TextFile.isProse("metrics.csv"))
        #expect(!TextFile.isProse("lib.rs"))
    }

    @Test func decodesUtf8StripsBomNormalizesNewlinesAndRejectsBinaryOrOversized() {
        var payload = Data([0xEF, 0xBB, 0xBF])
        payload.append(Data("hello\r\nworld\r!".utf8))
        #expect(TextFile.decode(payload) == .ready("hello\nworld\n!"))

        #expect(TextFile.decode(Data([0x41, 0x00, 0x42])) == .binary)
        #expect(TextFile.decode(Data([0xFF, 0xFE])) == .binary)
        #expect(TextFile.decode(Data(repeating: 0x61, count: 17), maxBytes: 16) == .tooLarge)
    }

    @Test func bareSharedTextLinksStayTappableInInlineMarkdown() {
        let shared = "sheprd://file/07e1c5d1-fbf4-5408-a41e-c08ed978d184-Agents-report.txt"
        #expect(InlineMarkdown.attributed(shared).runs.first?.link?.absoluteString == shared)
    }
}
