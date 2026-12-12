package org.sheprd.github

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.put
import org.sheprd.model.NewSources
import org.sheprd.model.NewWorkspaceRequest

/** A new worktree starts from the fetched pull head or a fresh issue branch. */
data class WorktreeItem(val label: String, val branch: String, val source: NewWorkspaceRequest.Source?)

suspend fun GitHubClient.worktreeItems(
    token: String,
    repository: NewSources.Repository,
    pulls: Boolean,
): List<WorktreeItem> = withContext(Dispatchers.IO) {
    require(repository.host.equals("github.com", ignoreCase = true))
    val field = if (pulls) "pullRequests" else "issues"
    val extra = if (pulls) "headRefName headRepositoryOwner { login }" else ""
    val query = """
        query(${'$'}owner: String!, ${'$'}repo: String!) {
          repository(owner: ${'$'}owner, name: ${'$'}repo) {
            items: $field(first: 100, states: OPEN, orderBy: {field: UPDATED_AT, direction: DESC}) {
              nodes { number title $extra }
            }
          }
        }
    """.trimIndent()
    val variables = buildJsonObject {
        put("owner", repository.owner)
        put("repo", repository.repo)
    }
    val root = graphql("github.com", token, query, variables)
    val repo = (root["data"] as? JsonObject)?.get("repository") as? JsonObject
    val nodes = (repo?.get("items") as? JsonObject)?.get("nodes") as? JsonArray
        ?: error("Could not read the repository")
    nodes.mapNotNull { worktreeItem(it as? JsonObject ?: return@mapNotNull null, pulls) }
}

internal fun worktreeItem(node: JsonObject, pulls: Boolean): WorktreeItem? {
    val number = (node["number"] as? JsonPrimitive)?.intOrNull?.takeIf { it > 0 } ?: return null
    val title = GitHubTextSanitizer.cleanLine((node["title"] as? JsonPrimitive)?.contentOrNull ?: return null)
    val label = "#$number $title".take(200)
    if (!pulls) {
        val slug = GitHubTextSanitizer.slug(title)
        return WorktreeItem(label, if (slug.isEmpty()) "$number" else "$number-$slug", null)
    }
    val head = (node["headRefName"] as? JsonPrimitive)?.contentOrNull ?: return null
    val owner = (node["headRepositoryOwner"] as? JsonObject)?.get("login") as? JsonPrimitive
    return WorktreeItem(label, "", NewWorkspaceRequest.Source.pull(number, head, owner?.contentOrNull))
}
