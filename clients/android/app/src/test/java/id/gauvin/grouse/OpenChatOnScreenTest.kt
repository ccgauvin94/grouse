// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import id.gauvin.grouse.ConnectionManager.Companion.opensChatOnScreen
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * When an open keeps the rows already on screen.
 *
 * 2026-12-09: tapping the "Grouse replied" notification for the chat that was left on
 * screen opened it with the right title and no messages. The open cleared the list, and
 * the core — which sends an open as the difference from what the client shows — had
 * nothing to send for a chat it was still showing.
 */
class OpenChatOnScreenTest {

    @Test
    fun `opening the chat on screen keeps its rows`() {
        assertTrue(opensChatOnScreen("20261210_51", "20261210_51"))
        assertTrue(opensChatOnScreen("roam:Phaethon:20261027_5", "roam:Phaethon:20261027_5"))
    }

    @Test
    fun `opening another chat clears the list for its paint`() {
        assertFalse(opensChatOnScreen("20261210_51", "20261209_29"))
        // The same raw id on a peer is a different chat.
        assertFalse(opensChatOnScreen("20261210_51", "roam:Phaethon:20261210_51"))
    }

    @Test
    fun `with nothing on screen every open is a fresh paint`() {
        assertFalse(opensChatOnScreen(null, "20261210_51"))
    }
}
