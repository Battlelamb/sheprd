package org.sheprd.remote.ui.workspaces

import org.sheprd.github.GitHubPullSummary
import org.sheprd.model.GitPullHandoff

/** A valid publication uses the regular PR route, including its workspace shortcuts. */
internal fun GitPullHandoff.destination(): GitHubPullSummary {
    require(valid)
    return GitHubPullSummary(
        host = server, owner = baseRepository.substringBefore('/'),
        repo = baseRepository.substringAfter('/'), number = number,
        title = "Pull request #$number", url = url, branch = headRef,
        publication = this,
    )
}
