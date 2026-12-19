package org.sheprd.vault

/** Why a vault entry is not offered for a request. The app words each one. */
enum class VaultMismatch {
    /** The entry's name is not the requested key. */
    NAME,

    /** Its scope names neither any computer nor this one. */
    COMPUTER,

    /** It lists repositories, and the request's repository is not one of them. */
    REPOSITORY,
}

/**
 * Which vault entries answer a pending request (docs/mobile-secret-vault-plan.md, Scoping).
 * The scope limits what the phone offers; the computer is the paired one the
 * request was fetched from, named by its device id.
 */
object VaultMatching {
    /** Every reason [entry] does not match [request] from computer [device]; empty when it matches. */
    fun mismatches(entry: VaultEntry, request: VaultRequest, device: String): Set<VaultMismatch> = buildSet {
        if (entry.name != request.key) add(VaultMismatch.NAME)
        if (!entry.scope.anyComputer && device !in entry.scope.computers) add(VaultMismatch.COMPUTER)
        val repositories = entry.scope.repositories.map(String::trim).filter(String::isNotEmpty)
        if (repositories.isNotEmpty()) {
            val asked = request.repository?.trim().orEmpty()
            if (asked.isEmpty() || asked !in repositories) add(VaultMismatch.REPOSITORY)
        }
    }

    fun matches(entry: VaultEntry, request: VaultRequest, device: String): Boolean =
        entry.canSend && mismatches(entry, request, device).isEmpty()

    /** The entry to offer as "Fill from vault", if any; names are unique, so there is at most one. */
    fun match(file: VaultFile, request: VaultRequest, device: String): VaultEntry? =
        file.entries.firstOrNull { matches(it, request, device) }

    /**
     * The pending request a `:::secret` card in pane [pane] stands for: same pane, key,
     * and destination. A card that names no destination takes the pane's request for its key.
     * A command's request has a card of its own, which names it by [id].
     */
    fun request(requests: List<VaultRequest>, pane: String, key: String, dest: String, id: String? = null): VaultRequest? {
        if (id != null) return requests.firstOrNull { it.id == id }
        val wantedKey = key.trim()
        val wantedDest = dest.trim()
        return requests.firstOrNull { request ->
            request.source != VaultRequestSource.COMMAND &&
                request.pane == pane &&
                request.key == wantedKey &&
                (wantedDest.isEmpty() || request.dest.trim() == wantedDest)
        }
    }
}

/** Words for destinations and receipts, shared by the card and its tests. */
object VaultWording {
    /** "Written to .env.local", or what a computer-wide or keychain write did. */
    fun written(dest: String): String {
        val trimmed = dest.trim()
        return when {
            trimmed.startsWith("env-file:") -> "Written to ${trimmed.removePrefix("env-file:")}"
            trimmed.startsWith("file:") -> "Written to ${trimmed.removePrefix("file:")}"
            trimmed.startsWith("keychain:") -> "Saved to the computer's keychain as ${trimmed.removePrefix("keychain:")}"
            trimmed == VaultScope.DESTINATION_ENV -> "Saved for agents started on this computer"
            else -> "Written to $trimmed"
        }
    }

    /** Where a destination points, for the card's details. */
    fun destination(dest: String): String {
        val trimmed = dest.trim()
        return when {
            trimmed.startsWith("env-file:") -> "${trimmed.removePrefix("env-file:")} (env file)"
            trimmed.startsWith("file:") -> "${trimmed.removePrefix("file:")} (file)"
            trimmed.startsWith("keychain:") -> "${trimmed.removePrefix("keychain:")} (keychain)"
            trimmed == VaultScope.DESTINATION_ENV -> "Environment of new agents"
            else -> trimmed
        }
    }

    fun refusal(reason: VaultRefusal?): String = when (reason) {
        VaultRefusal.UNKNOWN_REQUEST -> "The request was already answered or withdrawn."
        VaultRefusal.REQUEST_MISMATCH -> "The request no longer matches this key and destination."
        VaultRefusal.INVALID_NAME -> "The computer refused the key name."
        VaultRefusal.INVALID_DESTINATION -> "The computer refused the destination."
        VaultRefusal.TOO_LARGE -> "The value is too large."
        VaultRefusal.NO_WORKSPACE -> "The asking workspace is gone."
        VaultRefusal.OUTSIDE_ROOT -> "The destination is outside the worktree."
        VaultRefusal.NOT_IGNORED -> "Git does not ignore this file, so the secret could be committed."
        VaultRefusal.SUPERSEDED -> "The copy on the computer changed, so nothing was written."
        VaultRefusal.WRITE_FAILED -> "The computer could not write the file."
        VaultRefusal.UNKNOWN, null -> "The computer refused it."
    }

    fun mismatch(reason: VaultMismatch): String = when (reason) {
        VaultMismatch.NAME -> "different name"
        VaultMismatch.COMPUTER -> "not scoped to this computer"
        VaultMismatch.REPOSITORY -> "not scoped to this repository"
    }
}
