package org.sheprd.model

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonNames

/**
 * A paired desktop running `sheprd-remote-control`.
 */
@Serializable
data class Computer(
    val device: String,
    val name: String,
    val origins: List<String>,
    val fingerprint: Fingerprint,
    @SerialName("key_kind") val keyKind: KeyKind = KeyKind.HARDWARE_KEYSTORE,
    /** Keystore alias (when HARDWARE_KEYSTORE) or base64url PKCS8/raw key bytes (when SOFTWARE). */
    @SerialName("key_ref") val keyRef: String = "",
    val tags: List<String> = emptyList(),
    @SerialName("tags_updated_ms") val tagsUpdatedMs: Long = 0L,
    /** Whether Bluetooth desk presence holds alerts when this phone is near this computer. */
    val presence: Boolean = false,
    /** Fingerprint of the computer that vouched for this host (for SSH/cloud relays). */
    val via: String? = null,
    /** Saved relay route metadata for reaching this computer off-LAN. */
    val relay: RelayRecord? = null,
    /** Whether its person turned off its agents driving this app (`sheprd phone`). */
    @SerialName("agents_off") val agentsOff: Boolean = false,
) {
    /**
     * Ordered candidate HTTPS origins to dial: last-good origin first, then saved direct origins
     * (excluding unreachable loopback entries), then optional local relay proxy fallback.
     */
    fun sessionOrigins(last: String? = null, fallback: List<String> = emptyList()): List<String> {
        val result = LinkedHashSet<String>()
        if (last != null && (last in origins || last in fallback)) result.add(last)
        origins.filterTo(result) { isDirectOrigin(it) }
        result.addAll(fallback)
        return result.toList()
    }

    companion object {
        fun isDirectOrigin(origin: String): Boolean {
            if (!origin.startsWith("https://")) return false
            val host = try {
                java.net.URI(origin).host?.lowercase()?.trim('[', ']') ?: return false
            } catch (_: Exception) {
                return false
            }
            return host != "127.0.0.1" && host != "::1" && host != "localhost" && !host.endsWith(".localhost")
        }
    }

    @Serializable
    enum class KeyKind {
        @SerialName("hardware_keystore") HARDWARE_KEYSTORE,
        @SerialName("software") SOFTWARE,
    }
}

/** Relay reachability record pinned for a paired computer. */
@Serializable
data class RelayRecord(
    val route: String,
    val identity: String,
    val relays: List<String> = emptyList(),
)

/** Tag utility matching iOS `ComputerTags`. */
object ComputerTags {
    fun normalize(raw: String): String =
        raw.trim().lowercase().replace(Regex("\\s+"), "-").take(32)

    fun all(computers: List<Computer>): List<String> =
        computers.flatMap { it.tags }.distinct().sorted()
}

/** How text shortcuts are ordered below any pinned shortcuts. */
@Serializable
enum class ShortcutSort(val title: String) {
    @SerialName("most_used") MOST_USED("Most Used"),
    @SerialName("manual") MANUAL("Manual"),
}

/**
 * A reusable text shortcut synced across paired computers (`GET/PUT /api/v2/shortcuts`).
 * On the wire, and on iOS and the desktop, the trigger is the shortcut's `title` and the
 * expansion its `text`; lists saved before they synced used `trigger`/`expansion`.
 */
@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class TextShortcut(
    val id: String,
    @SerialName("title") @JsonNames("trigger") val trigger: String = "",
    @SerialName("text") @JsonNames("expansion") val expansion: String,
    val uses: Long = 0L,
    val pinned: Boolean = false,
) {
    /** Itself as a computer keeps it (the daemon's `tidied`), or `null` when one would drop it. */
    fun bounded(): TextShortcut? {
        if (id.isEmpty() || id.codePointCount(0, id.length) > MAX_ID ||
            !id.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '-' || it == '_' }
        ) return null
        val text = expansion.codePoints()
            .filter { !Character.isISOControl(it) || it == '\n'.code || it == '\t'.code }
            .limit(MAX_TEXT.toLong())
            .toArray().let { String(it, 0, it.size) }
        if (text.isBlank()) return null
        val words = trigger.split(Regex("\\s+")).filter { w -> w.isNotEmpty() && w.none { Character.isISOControl(it) } }
        val joined = words.joinToString(" ")
        val title = joined.codePoints().limit(MAX_TITLE.toLong()).toArray().let { String(it, 0, it.size) }.trimEnd()
        return copy(trigger = title, expansion = text)
    }

    /** The issue worktree prompt template riding in the list, which menus and lists hide. */
    val isReserved: Boolean get() = id == ISSUE_PROMPT_ID

    /** Its name in a menu: the trigger, or else the text's first line cut at 40 characters, as on iOS. */
    val label: String
        get() {
            trigger.trim().takeIf { it.isNotEmpty() }?.let { return it }
            val line = expansion.trim().lineSequence().firstOrNull().orEmpty()
            return if (line.codePointCount(0, line.length) > LABEL_LENGTH) {
                line.substring(0, line.offsetByCodePoints(0, LABEL_LENGTH)) + "…"
            } else {
                line
            }
        }

    /** Whether a computer would keep it as it is, so offering it in a menu is safe. */
    val isUsable: Boolean
        get() = bounded() != null && expansion.codePointCount(0, expansion.length) <= MAX_TEXT

    /**
     * [draft] with this shortcut's text added after it, a space between them
     * unless the draft is empty or already ends in a space or line break.
     */
    fun appendedTo(draft: String): String =
        if (draft.isEmpty() || draft.endsWith(" ") || draft.endsWith("\n")) draft + expansion else "$draft $expansion"

    companion object {
        /**
         * Reserved id of the editable first prompt for a worktree made from a GitHub issue.
         * It is kept as a shortcut so every computer syncs it, but is never offered as one.
         */
        const val ISSUE_PROMPT_ID = "sheprd-issue-prompt"
        const val ISSUE_PROMPT_TITLE = "Issue worktree prompt"

        /** Used while no template is saved; placeholders as in `IssueWorktrees.issuePrompt`. */
        const val DEFAULT_ISSUE_PROMPT = "Work on GitHub issue #{number} in {repository}.\n{url}"

        const val MAX_TITLE = 60
        const val MAX_TEXT = 4_000
        const val MAX_ID = 64
        private const val LABEL_LENGTH = 40

        /**
         * Built-in starter shortcuts seeded on a fresh install and offered by "Add Defaults" in
         * Settings. IDs match desktop, daemon, and iOS so adding defaults never duplicates entries.
         */
        val DEFAULTS: List<TextShortcut> = listOf(
            TextShortcut(
                id = "sheprd-default-review-agent",
                trigger = "Review agent",
                expansion = "Create a Sheprd tab and trigger a new ACP agent I can steer, sending a prompt to read and follow review.md from Sheprd's prompts folder (\$XDG_CONFIG_HOME/sheprd/prompts, ~/.config/sheprd/prompts, or %APPDATA%\\sheprd\\prompts on Windows) to review the code produced so far in this worktree.",
            ),
            TextShortcut(
                id = "sheprd-default-security-review",
                trigger = "Security review",
                expansion = "Create a Sheprd tab and trigger a new ACP agent I can steer, sending a prompt to read and follow security-review.md from Sheprd's prompts folder (\$XDG_CONFIG_HOME/sheprd/prompts, ~/.config/sheprd/prompts, or %APPDATA%\\sheprd\\prompts on Windows) to review the code produced so far in this worktree.",
            ),
            TextShortcut(
                id = "6F1C2B0E-3A4D-4E5F-8A9B-0C1D2E3F4A5B",
                trigger = "Proceed",
                expansion = "Proceed with anything that is left to do.",
            ),
            TextShortcut(
                id = "sheprd-default-interactive-explainer",
                trigger = "Interactive explainer",
                expansion = "Build a small interactive HTML explainer in a Sheprd browser tab so I can step through how this works, toggle cases, and annotate anything I want changed.",
            ),
            TextShortcut(
                id = "sheprd-default-track-in-sidebar",
                trigger = "Track in sidebar",
                expansion = "Add a live checklist panel in the Sheprd right sidebar to track progress, key findings, and one-click next-step buttons as we work.",
            ),
            TextShortcut(
                id = "sheprd-default-new-worktree-agent",
                trigger = "New worktree agent",
                expansion = "Create a new Git worktree in Sheprd and start a steerable ACP agent there to work on this in parallel without touching my current checkout.",
            ),
            TextShortcut(
                id = "sheprd-default-save-to-memory",
                trigger = "Save to memory",
                expansion = "Save the key decisions, gotchas, and useful commands from this session to Sheprd's shared repository memory so future agents across worktrees can reuse them.",
            ),
            TextShortcut(
                id = "sheprd-default-create-automation",
                trigger = "Create automation",
                expansion = "Write a Sheprd Luau automation script for this workflow, validate its plan with sheprd-automate check, and open it in Sheprd for my approval.",
            ),
            TextShortcut(
                id = "sheprd-default-pr-and-ci",
                trigger = "PR & CI status",
                expansion = "Check my branch's pull request, CI checks, and review comments via Sheprd, summarize what needs attention, and put action buttons in the right sidebar.",
            ),
            TextShortcut(
                id = "sheprd-default-test-in-vm",
                trigger = "Test in VM",
                expansion = "Reserve an available Sheprd virtual machine, run our build and tests inside it, and release the VM when finished.",
            ),
        )
    }
}

@Serializable
data class TextShortcuts(
    val shortcuts: List<TextShortcut> = emptyList(),
    @SerialName("updated_ms") val updatedMs: Long = 0L,
    val sort: ShortcutSort = ShortcutSort.MOST_USED,
) {
    /** Same shortcuts and sort, whatever [updatedMs]. */
    fun sameContent(other: TextShortcuts): Boolean = sort == other.sort && shortcuts == other.shortcuts

    /** Carries metadata (`uses`, `pinned`, or a non-default sort) an older daemon drops. */
    val hasMetadata: Boolean
        get() = sort != ShortcutSort.MOST_USED || shortcuts.any { it.uses > 0 || it.pinned }

    /** Itself within a computer's bounds: each tidied, no repeated id, at most [MAX_COUNT], sorted. */
    fun bounded(): TextShortcuts {
        val ids = HashSet<String>()
        val kept = ArrayList<TextShortcut>()
        for (shortcut in shortcuts) {
            if (kept.size >= MAX_COUNT) break
            val tidied = shortcut.bounded() ?: continue
            if (ids.add(tidied.id)) kept.add(tidied)
        }
        return copy(shortcuts = sortList(kept, sort))
    }

    /** Shortcuts with pinned items first and each group ordered by [sort]. */
    fun ordered(): List<TextShortcut> = sortList(shortcuts, sort)

    /** [ordered] without the reserved issue prompt, as menus and settings list them. */
    fun visible(): List<TextShortcut> = ordered().filterNot { it.isReserved }

    /** [visible] shortcuts a computer would keep, as the composer's menu offers them. */
    fun usable(): List<TextShortcut> = visible().filter { it.isUsable }

    /** The saved issue worktree prompt template, or the default when none is saved. */
    val issuePromptTemplate: String
        get() = shortcuts.firstOrNull { it.isReserved }?.expansion ?: TextShortcut.DEFAULT_ISSUE_PROMPT

    /** Whether a template other than the default is saved. */
    val hasCustomIssuePrompt: Boolean get() = shortcuts.any { it.isReserved }

    /**
     * Saves [template] as the issue worktree prompt; blank, `null`, or the default text removes
     * the saved one so the default applies. Unchanged when nothing differs.
     */
    fun withIssuePrompt(template: String?, nowMs: Long): TextShortcuts {
        val text = template?.takeUnless { it.isBlank() || it.trim() == TextShortcut.DEFAULT_ISSUE_PROMPT }
        val current = shortcuts.firstOrNull { it.isReserved }
        if (current?.expansion == text) return this
        val others = shortcuts.filterNot { it.isReserved }
        val next = if (text == null) {
            others
        } else {
            val saved = TextShortcut(TextShortcut.ISSUE_PROMPT_ID, TextShortcut.ISSUE_PROMPT_TITLE, text).bounded() ?: return this
            if (current?.expansion == saved.expansion) return this
            if (current == null && others.size >= MAX_COUNT) return this
            others + saved
        }
        return copy(shortcuts = next, updatedMs = nextStamp(nowMs))
    }

    private fun sortList(items: List<TextShortcut>, mode: ShortcutSort): List<TextShortcut> =
        when (mode) {
            ShortcutSort.MOST_USED -> items.sortedWith(compareByDescending<TextShortcut> { it.pinned }.thenByDescending { it.uses })
            ShortcutSort.MANUAL -> items.sortedByDescending { it.pinned }
        }

    private fun nextStamp(nowMs: Long): Long =
        maxOf(nowMs, if (updatedMs == Long.MAX_VALUE) Long.MAX_VALUE else updatedMs + 1L)

    fun expand(draft: String): String = expandWithMatch(draft).first

    fun expandWithMatch(draft: String): Pair<String, String?> {
        val trimmed = draft.trimEnd()
        val match = visible().firstOrNull { it.trigger.isNotBlank() && trimmed.endsWith(it.trigger) } ?: return draft to null
        val prefix = trimmed.removeSuffix(match.trigger)
        if (prefix.isNotEmpty() && !prefix.last().isWhitespace()) return draft to null
        return (prefix + match.expansion) to match.id
    }

    /** Switches sort order while keeping pinned shortcuts at the top. */
    fun withSort(mode: ShortcutSort, nowMs: Long): TextShortcuts {
        val sorted = sortList(shortcuts, mode)
        if (mode == sort && sorted == shortcuts) return this
        return copy(shortcuts = sorted, sort = mode, updatedMs = nextStamp(nowMs))
    }

    /** Records one use of [id], keeping pinned shortcuts at the top and (under MOST_USED) ordering by frequency. */
    fun recordingUse(id: String, nowMs: Long): TextShortcuts {
        val index = shortcuts.indexOfFirst { it.id == id && !it.isReserved }
        if (index < 0) return this
        val next = shortcuts.toMutableList()
        if (sort == ShortcutSort.MANUAL) {
            val current = next[index]
            val incremented = if (current.uses == Long.MAX_VALUE) Long.MAX_VALUE else current.uses + 1L
            next[index] = current.copy(uses = incremented)
            return copy(shortcuts = sortList(next, sort), updatedMs = nextStamp(nowMs))
        }
        val current = next.removeAt(index)
        val incremented = if (current.uses == Long.MAX_VALUE) Long.MAX_VALUE else current.uses + 1L
        val used = current.copy(uses = incremented)
        val place = next.indexOfFirst { it.pinned == used.pinned && it.uses <= used.uses }.let { found ->
            if (found >= 0) {
                found
            } else if (used.pinned) {
                next.indexOfFirst { !it.pinned }.let { if (it < 0) next.size else it }
            } else {
                next.size
            }
        }
        next.add(place, used)
        return copy(shortcuts = sortList(next, sort), updatedMs = nextStamp(nowMs))
    }

    /** Pins or unpins [id], keeping pinned shortcuts at the top whatever the sort. */
    fun togglingPin(id: String, nowMs: Long): TextShortcuts {
        val index = shortcuts.indexOfFirst { it.id == id }
        if (index < 0) return this
        val next = shortcuts.toMutableList()
        val toggled = next.removeAt(index).let { it.copy(pinned = !it.pinned) }
        val boundary = next.indexOfFirst { !it.pinned }.let { if (it < 0) next.size else it }
        next.add(boundary, toggled)
        return copy(shortcuts = sortList(next, sort), updatedMs = nextStamp(nowMs))
    }

    /** Moves [id] one slot earlier ([up]) or later within its pinned/unpinned group. */
    fun moving(id: String, up: Boolean, nowMs: Long): TextShortcuts {
        // Moves among visible shortcuts only, so a hidden reserved entry is never a neighbour.
        val next = visible().toMutableList()
        val index = next.indexOfFirst { it.id == id }
        if (index < 0) return this
        val other = if (up) index - 1 else index + 1
        if (other !in next.indices || next[other].pinned != next[index].pinned) return this
        val item = next[index]
        next[index] = next[other]
        next[other] = item
        return copy(shortcuts = next + shortcuts.filter { it.isReserved }, updatedMs = nextStamp(nowMs))
    }

    /** Built-in starter shortcuts whose id is not already in this list. */
    fun missingDefaults(): List<TextShortcut> {
        val existing = shortcuts.mapTo(HashSet()) { it.id }
        return TextShortcut.DEFAULTS.filterNot { it.id in existing }
    }

    /**
     * Appends any missing built-in starter shortcuts without changing existing entries,
     * stopping at [MAX_COUNT]. Unchanged when none are missing or the list is already full.
     */
    fun addingDefaults(nowMs: Long): TextShortcuts {
        val missing = missingDefaults()
        if (missing.isEmpty() || shortcuts.size >= MAX_COUNT) return this
        val room = MAX_COUNT - shortcuts.size
        val next = shortcuts + missing.take(room)
        return copy(shortcuts = sortList(next, sort), updatedMs = nextStamp(nowMs))
    }

    companion object {
        /** The most shortcuts a computer keeps. */
        const val MAX_COUNT = 64

        /** What a fresh install starts with: unedited (`updatedMs == 0`), so any edited list wins. */
        val DEFAULTS = TextShortcuts(shortcuts = TextShortcut.DEFAULTS, updatedMs = 0L)

        /**
         * Whether [remote] holds [local]'s shortcuts, or the same entries in order with
         * `uses`, `pinned`, and `sort` stripped by an older daemon.
         */
        fun sameOrStripped(remote: TextShortcuts, local: TextShortcuts): Boolean {
            if (remote.sameContent(local)) return true
            return !remote.hasMetadata &&
                remote.shortcuts.size == local.shortcuts.size &&
                remote.shortcuts.zip(local.shortcuts).all { (r, l) ->
                    r.id == l.id && r.trigger == l.trigger && r.expansion == l.expansion
                }
        }
    }
}

/** App appearance theme preference. Terminals stay dark in all modes. */
enum class AppAppearance(val title: String) {
    SYSTEM("System"),
    LIGHT("Light"),
    DARK("Dark"),
}

/** App typeface preference shared across Android and iOS, including geek coding fonts. */
enum class AppFont(
    val title: String,
    val subtitle: String,
    val isMonospace: Boolean = false,
) {
    SYSTEM("System", "Default sans-serif"),
    ROUNDED("Rounded", "Soft geometric"),
    SERIF("Serif", "Editorial serif"),
    MONO("System Mono", "Native monospace", isMonospace = true),
    FIRA_CODE("Fira Code", "Ligature dev mono", isMonospace = true),
    MONASPACE_NEON("Monaspace Neon", "GitHub neo-grotesque", isMonospace = true),
    MONASPACE_KRYPTON("Monaspace Krypton", "Mechanical hacker mono", isMonospace = true),
    VICTOR_MONO("Victor Mono", "Crisp narrow mono", isMonospace = true),
    FANTASQUE("Fantasque Mono", "Playful geek mono", isMonospace = true),
}

/** App text scale preference applied on top of comfortably readable base typography. */
enum class AppTextSize(val title: String, val scale: Float) {
    COMPACT("Compact", 0.90f),
    STANDARD("Standard", 1.00f),
    LARGE("Large", 1.12f),
    EXTRA_LARGE("Extra Large", 1.25f),
}

/** How web links inside chats and PRs open. */
enum class LinkOpening(val title: String) {
    IN_APP("In-App Custom Tab"),
    SYSTEM("Default Browser"),
}

/**
 * Android Live Progress notification styles mirroring iOS `LiveActivityStyle`:
 * Private, Minimal, Standard, Complete, Geek.
 */
enum class LiveActivityStyle(val title: String, val summary: String) {
    PRIVATE("Private", "Agent name and status only; computers send generic payloads."),
    MINIMAL("Minimal", "Chat title, computer name, and current status."),
    STANDARD("Standard", "Current step in plain words plus inline answer buttons."),
    COMPLETE("Complete", "Recent step trail, plan progress, and turn counts."),
    GEEK("Geek", "Raw tool commands without shell wrappers."),
}

/** How ongoing notifications group across hosts. */
enum class ActivityGrouping(val title: String, val summary: String) {
    ONE_PER_HOST("One per host", "Combines worktrees on each computer into one live notification."),
    ONE_FOR_ALL("One for all hosts", "Single live progress card across all computers; waiting questions take focus."),
    ONE_PER_AGENT("One per agent", "Each independent chat or terminal agent gets its own live notification."),
}

/** Configurable row line clamps for Home and Workspace lists. */
object RowLines {
    val choices = listOf(1, 2, 3, 4)
    const val TITLE_DEFAULT = 2
    const val DETAIL_DEFAULT = 2
    fun clamp(value: Int): Int = value.coerceIn(1, 4)
}

/** Canonical agent brand identifier normalization matching `assets/icons/agent-*.svg`. */
object AgentMark {
    private val known = setOf(
        "agy", "amp", "claude", "cline", "codex", "coordinator", "copilot", "cursor",
        "devin", "droid", "gemini", "grok", "hermes", "kilo", "kimi", "kiro",
        "letta", "maki", "mastracode", "muse", "omp", "opencode", "pi", "qodercli", "qwen",
    )

    fun named(agent: String?): String {
        val clean = agent?.trim()?.lowercase()?.replace(" ", "") ?: return "generic"
        if (clean in known) return clean
        return when {
            "antigravity" in clean || clean == "agy" -> "agy"
            "claude" in clean -> "claude"
            "codex" in clean -> "codex"
            "gemini" in clean -> "gemini"
            "copilot" in clean -> "copilot"
            "cursor" in clean -> "cursor"
            "opencode" in clean -> "opencode"
            "grok" in clean -> "grok"
            "amp" in clean -> "amp"
            "muse" in clean -> "muse"
            "kimi" in clean -> "kimi"
            "qwen" in clean -> "qwen"
            "devin" in clean -> "devin"
            else -> "generic"
        }
    }

    fun displayName(agent: String?): String {
        val raw = agent?.trim().orEmpty()
        if (raw.isEmpty()) return "Agent"
        return when (raw.lowercase()) {
            "agy", "antigravity" -> "Antigravity"
            "claude" -> "Claude"
            "codex" -> "Codex"
            "copilot" -> "Copilot"
            "gemini" -> "Gemini"
            "kimi" -> "Kimi Code"
            "muse" -> "Muse Code"
            "opencode" -> "OpenCode"
            "pi" -> "Pi"
            else -> raw.replaceFirstChar { it.uppercaseChar() }
        }
    }
}
