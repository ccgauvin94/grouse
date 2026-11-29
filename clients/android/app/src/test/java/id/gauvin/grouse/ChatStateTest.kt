// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The pure decisions behind the chat's scroll behaviour: where a returning reader was, what a
 *  finger takes hold of while a reply streams, and when that hold is released. No Compose here. */
class ChatStateTest {

    private val texts = mapOf(11L to "half a repl", 12L to "")
    private fun text(id: Long): String? = texts[id]

    @Test
    fun `reading position round trips through its saveable form`() {
        for (position in listOf(ReadingPosition(0, 0), ReadingPosition(42, 317))) {
            assertEquals(position, ReadingPosition.decode(position.encode()))
        }
    }

    @Test
    fun `a restored history position is not the bottom`() {
        assertTrue(ReadingPosition(0, 0).atBottom)
        assertFalse(ReadingPosition(3, 0).atBottom)
        assertFalse(ReadingPosition(0, 12).atBottom)
    }

    @Test
    fun `garbage saved state is ignored rather than scrolled to`() {
        assertNull(ReadingPosition.decode(null))
        assertNull(ReadingPosition.decode(""))
        assertNull(ReadingPosition.decode("1"))
        assertNull(ReadingPosition.decode("a:2"))
        assertNull(ReadingPosition.decode("-1:2"))
    }

    @Test
    fun `a finger takes the live reply as it stands`() {
        assertEquals(11L to "half a repl", holdAt(11L, null, ::text))
    }

    @Test
    fun `grabbing again does not re-freeze the row at the newest token`() {
        val held = 11L to "half a repl"
        assertEquals(held, holdAt(11L, held, ::text))
        // The message has grown since; the held text is what the reader is on.
        assertEquals("half a repl", holdAt(11L, held) { "half a reply, and more" }?.second)
    }

    @Test
    fun `an idle chat takes no hold, and a drag keeps the one it has`() {
        assertNull(holdAt(null, null, ::text))
        assertEquals(11L to "half a repl", holdAt(null, 11L to "half a repl", ::text))
    }

    @Test
    fun `a reply with nothing written yet is not held`() {
        assertNull(holdAt(12L, null, ::text))
    }

    @Test
    fun `a turn ending at the bottom releases the hold`() {
        assertTrue(releaseHold(null, atBottom = true))
        assertFalse(releaseHold(null, atBottom = false))
        // Still streaming: nothing to release yet.
        assertFalse(releaseHold(11L, atBottom = true))
    }
}
