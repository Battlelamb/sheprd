package org.sheprd.remote.ui.chat

import org.sheprd.model.AgentRoute
import org.sheprd.model.FileLink
import org.sheprd.model.Home
import org.sheprd.model.ScreenLink
import org.sheprd.model.WorkspaceKey
import org.sheprd.remote.data.MachineState
import org.sheprd.remote.ui.DetailRoute

/** Where a [ScreenLink] tapped in a chat leads: a screen to open, or why there is none. */
internal sealed interface ChatLinkOpening {
    data class Opens(val route: AgentRoute) : ChatLinkOpening
    data class Refused(val message: String) : ChatLinkOpening

    companion object {
        /** [link] as tapped in a chat on [device]. */
        fun of(link: ScreenLink, device: String, machines: List<MachineState>): ChatLinkOpening {
            val computer = link.computer(device, machines.map { it.computer })
                ?: return Refused("That is on a computer this phone is not paired with.")
            val home = machines.firstOrNull { it.computer.device == computer.device }?.home
                ?: return Refused("${computer.name} is not connected yet.")
            return AgentRoute.of(link.screen, computer.device, home)?.let(::Opens)
                ?: Refused("That is no longer on ${computer.name}.")
        }
    }
}

/** Where a [FileLink] tapped in a chat leads: a remote [DetailRoute.Files] target, or why it cannot open. */
internal sealed interface ChatFileOpening {
    data class Opens(val route: DetailRoute.Files) : ChatFileOpening
    data class Refused(val message: String) : ChatFileOpening

    companion object {
        fun of(
            link: FileLink,
            device: String,
            currentWorkspace: Home.Workspace?,
            machines: List<MachineState>,
        ): ChatFileOpening {
            val machine = machines.firstOrNull { it.computer.device == device }
                ?: return Refused("That computer is not paired with this phone.")
            val home = machine.home
                ?: return Refused("${machine.computer.name} is not connected yet.")
            val resolved = FileLink.resolve(link, currentWorkspace, home.workspaces)
                ?: return Refused("That file is outside ${machine.computer.name}’s open workspaces.")
            val branch = resolved.workspace.branch?.takeIf { it.isNotEmpty() }
                ?: return Refused("Files can only be opened on a workspace with an active branch.")
            return Opens(
                DetailRoute.Files(
                    key = WorkspaceKey(device, resolved.workspace.id),
                    branch = branch,
                    checkout = "",
                    path = resolved.relativePath,
                    line = resolved.startLine,
                    endLine = resolved.endLine,
                    absolutePath = resolved.absolutePath,
                ),
            )
        }
    }
}
