package org.sheprd.remote.ui.chat

import android.os.Build
import android.widget.Toast
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.sheprd.remote.ui.components.copyText

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ChatPrompt(text: String) {
    val context = LocalContext.current
    var actions by remember(text) { mutableStateOf(false) }
    val hold = if (text.isBlank()) Modifier else Modifier
        .pointerInput(text) { detectTapGestures(onLongPress = { actions = true }) }
        .semantics {
            onLongClick("Prompt actions") {
                actions = true
                true
            }
        }
    Surface(
        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f),
        shape = MaterialTheme.shapes.large,
        modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
            modifier = Modifier.fillMaxWidth().then(hold).padding(14.dp),
        )
    }
    if (actions) {
        ModalBottomSheet(onDismissRequest = { actions = false }) {
            TextButton(onClick = {
                actions = false
                if (!copyText(context, "Prompt", text)) {
                    Toast.makeText(context, "Couldn't copy prompt", Toast.LENGTH_SHORT).show()
                } else if (Build.VERSION.SDK_INT < 33) {
                    Toast.makeText(context, "Prompt copied", Toast.LENGTH_SHORT).show()
                }
            }, modifier = Modifier.fillMaxWidth()) { Text("Copy prompt") }
        }
    }
}
