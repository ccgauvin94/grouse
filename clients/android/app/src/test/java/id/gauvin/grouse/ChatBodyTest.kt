// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * What the chat area shows while a chat opens.
 *
 * 2026-12-09: every tap cleared the chat and showed "Loading conversation" until the
 * core's paint landed — a spinner flash on a chat that was cached and painted within
 * milliseconds. A tap now waits blank, and only a slow wait (nothing cached) spins.
 */
class ChatBodyTest {

    private fun body(
        empty: Boolean = true,
        busy: Boolean = false,
        openPending: Boolean = false,
        openSlow: Boolean = false,
        replayActive: Boolean = false,
    ) = chatBodyFor(empty, busy, openPending, openSlow, replayActive)

    @Test
    fun `a tap that has not painted yet shows nothing`() {
        assertEquals(ChatBody.BLANK, body(openPending = true))
    }

    @Test
    fun `a tap waiting on a replay with progress still shows nothing until it is slow`() {
        assertEquals(ChatBody.BLANK, body(openPending = true, replayActive = true))
    }

    @Test
    fun `a slow tap shows the spinner`() {
        assertEquals(ChatBody.SPINNER, body(openPending = true, openSlow = true))
    }

    @Test
    fun `a reload with nothing on screen shows the spinner at once`() {
        assertEquals(ChatBody.SPINNER, body(replayActive = true))
    }

    @Test
    fun `rows on screen always show the list`() {
        assertEquals(ChatBody.LIST, body(empty = false, openPending = true, openSlow = true, replayActive = true))
    }

    @Test
    fun `a running turn shows the list even with no rows`() {
        assertEquals(ChatBody.LIST, body(busy = true, openPending = true))
    }

    @Test
    fun `an empty chat nobody is waiting on shows the landing`() {
        assertEquals(ChatBody.LANDING, body())
    }
}
