package org.sheprd.remote.ui.github

import androidx.compose.material3.*
import androidx.compose.runtime.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.sheprd.github.hostedPull
import org.sheprd.model.NewWorkspaceRequest
import org.sheprd.model.PaneKey
import org.sheprd.model.WorkspaceKey
import org.sheprd.remote.data.FleetController

/** Existing workspace navigation is always local. Creating a checkout is explicit,
 * with freshly verified repository, account and remote revision. */
@Composable
internal fun ReviewWorkspaces(
    fleet: FleetController, tools: ReviewTools, open: (WorkspaceKey) -> Unit, terminal: (PaneKey) -> Unit,
) {
    val review = tools.review ?: return
    val state by fleet.state.collectAsState()
    val scope = rememberCoroutineScope()
    var chosen by remember(review.revision, review.viewer) { mutableStateOf<WorkspaceKey?>(null) }
    var running by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf("") }
    val pr = review.target
    val owner = review.headRepository.substringBefore('/')
    val canCreate = !tools.blocked && !tools.busy && !tools.stale && !tools.loading && !tools.uncertain &&
        review.open && owner.isNotBlank() && pr.number in 1..Int.MAX_VALUE.toLong()
    state.machines.forEach { machine ->
        val device = machine.computer.device
        val workspaces = machine.home?.workspaces.orEmpty()
        val linked = workspaces.filter { it.hostedPull()?.id.equals(pr.id, true) }
        linked.forEach { workspace ->
            TextButton(onClick = { open(WorkspaceKey(device, workspace.id)) }) {
                Text("Open " + workspace.label + " · " + machine.computer.name)
            }
        }
        val checkout = workspaces.firstOrNull {
            it.github?.host.equals(pr.host, true) && it.github?.fullName.equals(pr.fullRepo, true)
        }
        if (linked.isEmpty() && checkout != null && canCreate) {
            val key = WorkspaceKey(device, checkout.id)
            TextButton(enabled = !running, onClick = { chosen = key }) {
                Text("Work on PR · " + machine.computer.name)
            }
            if (chosen == key) {
                AlertDialog(onDismissRequest = { chosen = null }, title = { Text("Create a workspace?") },
                    text = { Text(pr.id + " · @" + review.login + "\n" + review.headRepository + " · " +
                        review.branch + " · " + review.head.take(10) + "\nNew terminal on " +
                        machine.computer.name + " from " + checkout.cwd + ". No prompt will be sent.") },
                    confirmButton = {
                        TextButton(onClick = {
                            chosen = null
                            error = ""
                            running = true
                            scope.launch {
                                try {
                                    val repo = fleet.newSources(device, checkout.cwd)?.repository
                                    if (repo == null || !repo.host.equals(pr.host, true) ||
                                        !(repo.owner + "/" + repo.repo).equals(pr.fullRepo, true)) {
                                        error = "Cannot verify the source repository. Check the computer and its version."
                                        return@launch
                                    }
                                    val fresh = fleet.github.reviews.read(pr, fleet.reviewCredential(pr))
                                    if (!fresh.matchesRevision(review) || !fresh.open || tools.review !== review) {
                                        error = "Account or revision changed. Refresh and review again."
                                        return@launch
                                    }
                                    val pane = fleet.createWorkspace(device, NewWorkspaceRequest(
                                        cwd = checkout.cwd, agent = "", opens = "shell", session = checkout.session,
                                        title = pr.fullRepo + " #" + pr.number,
                                        source = NewWorkspaceRequest.Source.pull(pr.number.toInt(), review.branch, owner),
                                    )).getOrNull()
                                    if (pane != null) terminal(pane)
                                    else error = "No confirmation. Inspect Workspaces before trying again."
                                } catch (e: CancellationException) { throw e }
                                catch (_: Exception) { error = "Could not verify checkout. Refresh and try again." }
                                finally { running = false }
                            }
                        }) { Text("Create worktree") }
                    }, dismissButton = { TextButton(onClick = { chosen = null }) { Text("Cancel") } })
            }
        }
    }
    if (running) { LinearProgressIndicator(); Text("Verifying source and creating worktree…") }
    if (error.isNotBlank()) Text(error)
}
