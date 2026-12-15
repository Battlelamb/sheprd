package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Test

class InlineMarkdownTests {
    @Test
    fun parsesBoldFileLinksFromAgentSummaries() {
        val raw = "**[home.rs](file:///Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view/home.rs#L234-L305) & [view.rs](file:///Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view.rs#L555-L565)**: Kept the welcome footer's `.flex_1()` layout steady."
        val spans = InlineMarkdown.parse(raw)
        assertEquals(
            listOf(
                InlineSpan(
                    text = "home.rs",
                    bold = true,
                    link = "file:///Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view/home.rs#L234-L305",
                ),
                InlineSpan(text = " & ", bold = true),
                InlineSpan(
                    text = "view.rs",
                    bold = true,
                    link = "file:///Users/penso/.herdr/worktrees/herdr-gpui/worktree-misty-quartz-06e2/crates/sheprd-gpui/src/chat/view.rs#L555-L565",
                ),
                InlineSpan(text = ": Kept the welcome footer's "),
                InlineSpan(text = ".flex_1()", code = true),
                InlineSpan(text = " layout steady."),
            ),
            spans,
        )
    }

    @Test
    fun parsesInlineFormattingInsideLinkLabelsAndBalancedBrackets() {
        val raw = "[note] see [`home.rs`](file:///repo/home.rs#L10) and [Wiki](https://en.wikipedia.org/wiki/Rust_(programming_language))"
        val spans = InlineMarkdown.parse(raw)
        assertEquals(
            listOf(
                InlineSpan(text = "[note] see "),
                InlineSpan(text = "home.rs", code = true, link = "file:///repo/home.rs#L10"),
                InlineSpan(text = " and "),
                InlineSpan(text = "Wiki", link = "https://en.wikipedia.org/wiki/Rust_(programming_language)"),
            ),
            spans,
        )
    }

    @Test
    fun stripsUnsafeLinkTargetsWhileKeepingLabelText() {
        val raw = "[bad](javascript:alert(1)) [smb](file://other-host/share/a.rs) [ok](file:///repo/a.rs)"
        val spans = InlineMarkdown.parse(raw)
        assertEquals(
            listOf(
                InlineSpan(text = "bad", link = null),
                InlineSpan(text = " "),
                InlineSpan(text = "smb", link = null),
                InlineSpan(text = " "),
                InlineSpan(text = "ok", link = "file:///repo/a.rs"),
            ),
            spans,
        )
    }

    @Test
    fun preservesUnderscoresInsideIdentifiersAndHandlesNestedBoldItalic() {
        val spans = InlineMarkdown.parse("use foo_bar_baz and **hello *world*** and ~~old~~")
        assertEquals(
            listOf(
                InlineSpan(text = "use foo_bar_baz and "),
                InlineSpan(text = "hello ", bold = true),
                InlineSpan(text = "world", bold = true, italic = true),
                InlineSpan(text = " and "),
                InlineSpan(text = "old", strike = true),
            ),
            spans,
        )
    }

    @Test
    fun handlesLocalAndWebPicturesAndSharedFileUrls() {
        val spans = InlineMarkdown.parse("![shot](/tmp/a.png) ![web](https://x.test/a.png) sheprd://file/0123abcd-0123-4567-89ab-0123456789ab-app.apk.")
        assertEquals(
            listOf(
                InlineSpan(text = "shot "),
                InlineSpan(text = "web", link = "https://x.test/a.png"),
                InlineSpan(text = " "),
                InlineSpan(
                    text = "sheprd://file/0123abcd-0123-4567-89ab-0123456789ab-app.apk",
                    link = "sheprd://file/0123abcd-0123-4567-89ab-0123456789ab-app.apk",
                ),
                InlineSpan(text = "."),
            ),
            spans,
        )
    }
}
