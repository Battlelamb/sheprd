package org.sheprd.remote.ui.design

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import org.sheprd.model.InboxAction

@Composable
internal fun InboxSelectionBar(
    snooze: Int, settle: Int, read: Int, wake: Int, reopen: Boolean,
    mute: Int = 0, unmute: Int = 0,
    perform: (InboxAction) -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.SpaceEvenly) {
        if (wake > 0) {
            TextButton(onClick = { perform(InboxAction.WAKE) }) { Text(if (reopen) "Reopen $wake" else "Wake $wake") }
        } else {
            TextButton(onClick = { perform(InboxAction.SNOOZE) }, enabled = snooze > 0) { Text("Snooze $snooze") }
            TextButton(onClick = { perform(InboxAction.SETTLE) }, enabled = settle > 0) { Text("Settle $settle") }
        }
        TextButton(onClick = { perform(InboxAction.READ) }, enabled = read > 0) { Text("Read $read") }
        Box {
            TextButton(onClick = { menu = true }) { Text("More") }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                if (mute > 0) DropdownMenuItem(text = { Text("Mute push notifications ($mute)") },
                    onClick = { menu = false; perform(InboxAction.MUTE_PUSH) })
                if (unmute > 0) DropdownMenuItem(text = { Text("Unmute push notifications ($unmute)") },
                    onClick = { menu = false; perform(InboxAction.UNMUTE_PUSH) })
                listOf("Mark unread" to InboxAction.UNREAD, "Favorite" to InboxAction.FAVORITE,
                    "Unfavorite" to InboxAction.UNFAVORITE).forEach { (title, action) ->
                    DropdownMenuItem(text = { Text(title) }, onClick = { menu = false; perform(action) })
                }
            }
        }
    }
}
