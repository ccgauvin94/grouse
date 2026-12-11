// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** The chat-list mark for a chat whose turn is still running while another chat (or no
 *  chat) is on screen. One look for every list: drawer, projects, roam. */
@Composable
fun RunningTurnMarker() {
    Spacer(Modifier.width(10.dp))
    CircularProgressIndicator(
        modifier = Modifier.size(14.dp).semantics { contentDescription = "Turn in progress" },
        strokeWidth = 2.dp,
        color = MaterialTheme.colorScheme.primary,
    )
}
