// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

/**
 * Foreground service whose only job is to keep the process (and thus the ACP socket) alive
 * while there is WORK to lose: a turn still on the wire, or a prompt already sent and still
 * queued. `ConnectionManager.syncService()` is the single gate — it starts this only when the
 * app is backgrounded AND `hasWorkToProtect()`, and stops it the moment either stops being
 * true. ConnectionManager — the process singleton — owns the actual socket; this just holds
 * the process up.
 *
 * It is deliberately NOT held for an idle connection. An app in the background is supposed to
 * sleep, and a foreground service is the only way Android will keep a socket alive — at the
 * price of a notification for as long as it runs. Holding one for "the app is open in the
 * background" meant a permanent notification; UnifiedPush is the path that wakes a sleeping
 * phone (docs/NOTIFICATIONS.md).
 *
 * Type is `specialUse`, not `dataSync`: Android 14+ caps dataSync FGS runs at ~10 minutes,
 * which would itself drop the turn it exists to protect.
 *
 * START_STICKY + a null intent means a process the system reclaimed restarts the service on
 * its own — onStartCommand then re-pokes the connection through ConnectionManager.
 */
class ConnectionService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val n = Notifier(this).ongoing("Finishing your reply…")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(Notifier.ID_ONGOING, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(Notifier.ID_ONGOING, n)
        }
        // A START_STICKY restart delivers a NULL intent: the process was
        // reclaimed and no Activity runs, so nothing else re-establishes the
        // wires. A normal startService (non-null intent) has the app alive and
        // its own connect path — rekindling here would only double-connect.
        if (intent == null) {
            ConnectionManager.get(applicationContext).rekindleOnServiceStart()
        }
        return START_STICKY
    }
}
