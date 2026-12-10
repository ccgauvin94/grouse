// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import android.app.Application
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner

/** Tracks whole-app foreground/background so ConnectionManager can decide when to notify. */
class GooseApp : Application() {
    override fun onCreate() {
        super.onCreate()
        // NOT installed: `AndroidContext.installOnce(this)` broke roam behind a VPN
        // (0.3.56). See the note on AndroidContext before calling it again.
        val cm = ConnectionManager.get(this)
        Push.refresh(this)   // re-register the UnifiedPush endpoint if push is enabled
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) = cm.setForeground(true)
            override fun onStop(owner: LifecycleOwner) = cm.setForeground(false)
        })
    }
}
