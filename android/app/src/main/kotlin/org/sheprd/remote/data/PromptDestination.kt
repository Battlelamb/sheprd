package org.sheprd.remote.data

import org.sheprd.model.ChatCommand
import org.sheprd.model.ChatItem
import org.sheprd.model.PaneKey
import org.sheprd.model.hints

/** Snapshot the selected row. Another chat may later reuse the same pane. */
internal data class PromptDestination(val key: PaneKey, val pin: String, val workspace: String, val epoch: String?) {
    suspend fun checkedEpoch(box: PhoneOutbox, current: () -> PromptDestination?): String {
        check(box.canSendContext(key, pin)) { "Check the outbox and send earlier messages first." }
        check(!epoch.isNullOrBlank() && this == current()) {
            "Reconnect or update the computer and select the chat again."
        }
        return epoch
    }

    suspend fun validate(fleet: FleetController) = checkedEpoch(fleet.outbox) {
        val state = fleet.state.value
        if (state.demoMode || state.machines.none {
                it.computer.device == key.device && it.status == MachineLinkState.ONLINE
            }) null
        else state.chatItems.firstOrNull { it.key == key }?.promptDestination
    }

    suspend fun send(fleet: FleetController, text: String): String? {
        val expected = validate(fleet)
        val (client, bearer) = fleet.sessionFor(key.device)
        check(client.draftSource(workspace, key.pane, null, bearer).epoch == expected) {
            "Chat changed. Select the destination again."
        }
        val prompt = ChatCommand.Prompt(text, shortcuts = fleet.settings.value.shortcuts.hints())
        return client.sendCommand(prompt, key.pane, bearer, validate(fleet))
    }
}

internal val ChatItem.promptDestination: PromptDestination
    get() = PromptDestination(key, computer.fingerprint.hex, workspace.id, chat.summary?.epoch)
