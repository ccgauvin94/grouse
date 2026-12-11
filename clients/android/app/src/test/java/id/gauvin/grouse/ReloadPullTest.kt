// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The pull-up handle: a pull fetches only what changed; a longer pull replays the chat.
 *
 * 2026-12-11: the pull always did the full replay, which re-downloads a long chat to
 * pick up one message. The changes-only refresh now checks the server's message count
 * before deciding nothing changed, so it is safe as the default.
 */
class ReloadPullTest {
    private val stop = 100f

    @Test
    fun `a pull past the first stop at the bottom fetches changes`() {
        assertEquals(ReloadPull.CHANGES, reloadPullAction(-100f, stop, atBottom = true))
        assertEquals(ReloadPull.CHANGES, reloadPullAction(-219f, stop, atBottom = true))
    }

    @Test
    fun `a pull past the second stop reloads everything, scrolled back or not`() {
        assertEquals(ReloadPull.FULL, reloadPullAction(-220f, stop, atBottom = true))
        assertEquals(ReloadPull.FULL, reloadPullAction(-260f, stop, atBottom = false))
    }

    @Test
    fun `scrolled back, the first stop only jumps to the newest`() {
        assertEquals(ReloadPull.TAIL, reloadPullAction(-150f, stop, atBottom = false))
    }

    @Test
    fun `a short drag jumps to the newest and no drag does nothing`() {
        assertEquals(ReloadPull.TAIL, reloadPullAction(-20f, stop, atBottom = true))
        assertEquals(ReloadPull.NONE, reloadPullAction(-5f, stop, atBottom = true))
        assertEquals(ReloadPull.NONE, reloadPullAction(0f, stop, atBottom = true))
    }

    @Test
    fun `the label names what release will do`() {
        assertEquals("Release to reload the whole chat", reloadPullLabel(-230f, stop, true, null))
        assertEquals("Release to get new messages · pull further to reload all",
            reloadPullLabel(-120f, stop, true, null))
        assertEquals("Offline", reloadPullLabel(0f, stop, true, "Offline"))
    }
}
