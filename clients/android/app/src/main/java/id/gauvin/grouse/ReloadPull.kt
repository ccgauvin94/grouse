// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

/** What releasing the chat's pull-up handle does. */
enum class ReloadPull { NONE, TAIL, CHANGES, FULL }

/** How much further than the first stop a pull must go to reach the full reload. */
const val FULL_RELOAD_PULL_FACTOR = 2.2f

/**
 * The pull-up handle's rule. `drag` is the handle's travel in pixels (negative is up),
 * `threshold` the first stop.
 *
 * - Past the first stop at the bottom of the chat: fetch only what changed (the core's
 *   QUICK refresh — the server's message count is checked first, so a chat another
 *   device moved on is fetched, not skipped).
 * - Past the first stop while scrolled back: just jump to the newest message; the
 *   reader asked to see the end, not to re-download.
 * - Past the second stop, anywhere: replay the whole chat from the server (FULL).
 * - A short drag: jump to the newest message.
 */
fun reloadPullAction(drag: Float, threshold: Float, atBottom: Boolean): ReloadPull = when {
    drag <= -threshold * FULL_RELOAD_PULL_FACTOR -> ReloadPull.FULL
    drag <= -threshold -> if (atBottom) ReloadPull.CHANGES else ReloadPull.TAIL
    drag < -8f -> ReloadPull.TAIL
    else -> ReloadPull.NONE
}

/** The line under the handle while it is pulled, or `idle` when it is not. */
fun reloadPullLabel(drag: Float, threshold: Float, atBottom: Boolean, idle: String?): String? =
    when (reloadPullAction(drag, threshold, atBottom)) {
        ReloadPull.FULL -> "Release to reload the whole chat"
        ReloadPull.CHANGES -> "Release to get new messages · pull further to reload all"
        ReloadPull.TAIL -> if (drag <= -threshold) "Release to jump to the newest" else "Pull up to reload"
        ReloadPull.NONE -> idle
    }
