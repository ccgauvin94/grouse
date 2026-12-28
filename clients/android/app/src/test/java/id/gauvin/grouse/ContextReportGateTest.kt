// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ContextReportGateTest {
    @Test
    fun `pre-compaction reply is stale and the queued fresh reply is accepted`() {
        val gate = ContextReportGate()
        val old = gate.begin("chat")
        gate.invalidate("chat")
        val fresh = gate.begin("chat")

        assertEquals(old, gate.complete("chat"))
        assertFalse(gate.isFresh(old))
        assertEquals(fresh, gate.complete("chat"))
        assertTrue(gate.isFresh(fresh))
    }

    @Test
    fun `invalidation after callback but before paint is still rejected`() {
        val gate = ContextReportGate()
        val request = gate.begin("chat")
        assertEquals(request, gate.complete("chat"))
        assertTrue(gate.isFresh(request))

        gate.invalidate("chat")

        assertFalse(gate.isFresh(request))
    }

    @Test
    fun `timeout preserves the late reply and a newer request can still be awaited`() {
        val gate = ContextReportGate()
        val old = gate.begin("chat")
        assertTrue(gate.timeout(old))
        assertFalse(gate.awaiting("chat"))

        gate.invalidate("chat")
        val fresh = gate.begin("chat")
        assertTrue(gate.awaiting("chat"))

        assertEquals(old, gate.complete("chat"))
        assertFalse(gate.isFresh(old))
        assertEquals(fresh, gate.complete("chat"))
        assertTrue(gate.isFresh(fresh))
    }

    @Test
    fun `failed RPC is abandoned without blocking the next request`() {
        val gate = ContextReportGate()
        val failed = gate.begin("chat")
        assertTrue(gate.abandon(failed))
        assertFalse(gate.abandon(failed))

        val next = gate.begin("chat")
        assertEquals(next, gate.complete("chat"))
        assertTrue(gate.isFresh(next))
    }

    @Test
    fun `sessions retain request order and independent generations`() {
        val gate = ContextReportGate()
        val first = gate.begin("a")
        val second = gate.begin("b")
        gate.invalidate("a")

        assertEquals(first, gate.complete("a"))
        assertFalse(gate.isFresh(first))
        assertEquals(second, gate.complete("b"))
        assertTrue(gate.isFresh(second))
        assertNull(gate.complete("b"))
    }

    @Test
    fun `unsolicited or mismatched reply does not consume the queue`() {
        val gate = ContextReportGate()
        val request = gate.begin("chat")

        assertNull(gate.complete("other"))
        assertTrue(gate.awaiting("chat"))
        assertEquals(request, gate.complete("chat"))
    }

    @Test
    fun `abandoning a completed request cannot remove a newer equal request`() {
        val gate = ContextReportGate()
        val first = gate.begin("chat")
        val second = gate.begin("chat")
        assertNotEquals(first.id, second.id)
        assertEquals(first.generation, second.generation)

        assertEquals(first, gate.complete("chat"))
        assertFalse(gate.abandon(first))
        assertEquals(second, gate.complete("chat"))
        assertTrue(gate.isFresh(second))
    }

    @Test
    fun `late timeout cannot expire a completed request`() {
        val gate = ContextReportGate()
        val request = gate.begin("chat")
        assertEquals(request, gate.complete("chat"))

        assertFalse(gate.timeout(request))
        assertFalse(gate.awaiting("chat"))
    }
}
