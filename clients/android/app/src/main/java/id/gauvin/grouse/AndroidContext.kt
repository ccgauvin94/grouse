// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import android.content.Context
import android.util.Log

/** Hands the JVM and the application Context to the Rust core, once.
 *
 *  iroh's DNS resolver (and netdev's interface list) read the phone's network
 *  state through JNI. The app reaches the core through JNA, which passes no JVM,
 *  so those readers panicked with "android context was not initialized" and iroh
 *  fell back to public name servers: roam resolved names through 8.8.8.8 whatever
 *  network or VPN the phone was on (core/grouse-core/src/android_context.rs).
 *
 *  NOT CALLED TODAY. 0.3.56 called it from `Application.onCreate` and roam stopped
 *  connecting on a phone with a VPN up: that VPN's network reports an EMPTY list
 *  of DNS servers (Android itself then asks the underlying network's). iroh takes
 *  a system configuration that reads successfully as-is, so it built a resolver
 *  with no name servers and every dial timed out after 30 s. Its fallback to public
 *  name servers applies only when the read FAILS, which is what the missing
 *  context used to cause. Measured 2026-12-09: five failed dials with the VPN on,
 *  connected 14 s after it was turned off.
 *
 *  The endpoint is built inside goose-roaming, which takes no resolver, so the
 *  core cannot add fallback servers to the system's list. Until it can (or iroh
 *  treats an empty list as a failed read), leaving the context out is the working
 *  configuration: all lookups go to public name servers, as before 0.3.56.
 *
 *  If called: from `Application.onCreate`, BEFORE the core is created. A library
 *  built before the entry point existed has no such symbol; that is caught and
 *  logged, and the core then behaves as it did before. */
object AndroidContext {
    @JvmStatic
    private external fun install(context: Context): Boolean

    fun installOnce(context: Context) {
        val result = runCatching {
            // The same library JNA loads for the uniffi bindings; loading it here
            // first is what makes the JNI symbol below resolvable.
            System.loadLibrary("grouse_core")
            install(context.applicationContext)
        }
        val outcome = result.fold(
            onSuccess = { if (it) "installed" else "refused by the core" },
            onFailure = { "unavailable (${it.javaClass.simpleName}: ${it.message})" },
        )
        runCatching { Log.i("GrouseCore", "android context: $outcome") }
    }
}
