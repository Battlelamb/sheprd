package org.sheprd.model

import kotlinx.serialization.Serializable

@Serializable
data class GitPullHandoff(
    val provider: String, val server: String, val baseRepository: String, val headRepository: String,
    val number: Long, val url: String, val baseRef: String, val headRef: String, val baseOid: String,
    val headOid: String, val workingBranch: String, val account: String,
) {
    val valid: Boolean get() {
        val slug = Regex("[a-zA-Z0-9_-][a-zA-Z0-9_.-]*/[a-zA-Z0-9_-][a-zA-Z0-9_.-]*")
        return provider == "github" && server == "github.com" && number > 0 &&
            listOf(baseRepository, headRepository).all { slug.matches(it) } &&
            listOf(baseOid, headOid).all { it.matches(Regex("[0-9a-fA-F]{40}")) } &&
            listOf(baseRef, headRef, workingBranch, account).all { it.isNotBlank() } &&
            url == "https://$server/$baseRepository/pull/$number"
    }
}
