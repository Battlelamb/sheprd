package org.sheprd.remote.ui.design

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.text.font.FontFamily

@Composable
internal fun ReviewThreadLabel(location: String, resolved: Boolean, outdated: Boolean) {
    Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs)) {
        Text(location, style = MaterialTheme.typography.labelMedium, fontFamily = FontFamily.Monospace)
        Text(if (resolved) "✓ Resolved" else "Open conversation", style = MaterialTheme.typography.titleSmall)
        if (outdated) Text("Outdated", style = MaterialTheme.typography.labelMedium)
    }
}

@Composable
internal fun ReviewDestination(account: String, target: String, head: String) {
    Column(verticalArrangement = Arrangement.spacedBy(Tokens.Space.xs)) {
        Text("GitHub · @$account", style = MaterialTheme.typography.titleMedium)
        Text(target, style = MaterialTheme.typography.bodyMedium)
        Text(head, style = MaterialTheme.typography.labelMedium, fontFamily = FontFamily.Monospace)
    }
}
