// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CompactionContextPolicyTest {
    @Test
    fun `background completion remains valid after another chat starts`() {
        val tracker = CompactionSessionTracker()
        tracker.start("a")
        tracker.start("b")

        assertTrue(tracker.contains("a"))
        assertTrue(tracker.finish("a"))
        assertFalse(tracker.finish("a"))
        assertTrue(tracker.contains("b"))
    }

    @Test
    fun `status completion and run-end backstop cannot invalidate twice`() {
        val tracker = CompactionSessionTracker()
        tracker.start("chat")

        assertTrue(tracker.finish("chat"))
        assertFalse(tracker.finish("chat"))
    }

    @Test
    fun `routing id alone does not buy a tokenization`() {
        assertFalse(
            shouldRefreshContextReport(
                sessionId = "chat", activeSessionId = "chat", hasVisibleReport = false,
                hasCache = false, hasPending = false,
            )
        )
    }

    @Test
    fun `destination switch paints its own cache rather than the old chat report`() {
        val cache = mapOf("a" to "report A", "b" to "report B")

        assertEquals("report B", contextReportForDestination("b", "a", "report A", cache))
        assertEquals("new report A", contextReportForDestination("a", "a", "new report A", cache))
        assertEquals("report A", contextReportForDestination("a", "a", null, cache))
        assertNull(contextReportForDestination(null, "a", "report A", cache))
    }

    @Test
    fun `visible cached or pending report refreshes only its own active chat`() {
        assertTrue(
            shouldRefreshContextReport(
                sessionId = "chat", activeSessionId = "chat", hasVisibleReport = true,
                hasCache = false, hasPending = false,
            )
        )
        assertTrue(
            shouldRefreshContextReport(
                sessionId = "chat", activeSessionId = "chat", hasVisibleReport = false,
                hasCache = true, hasPending = false,
            )
        )
        assertTrue(
            shouldRefreshContextReport(
                sessionId = "chat", activeSessionId = "chat", hasVisibleReport = false,
                hasCache = false, hasPending = true,
            )
        )
        assertFalse(
            shouldRefreshContextReport(
                sessionId = "background", activeSessionId = "chat", hasVisibleReport = true,
                hasCache = true, hasPending = true,
            )
        )
    }
}
