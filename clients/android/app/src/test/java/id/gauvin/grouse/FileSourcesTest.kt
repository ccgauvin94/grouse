// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/** Size metadata is part of the upload contract, not a display hint. */
class FileSourcesTest {

    @Test
    fun `missing size is rejected instead of becoming an empty upload`() {
        val error = assertThrows(IllegalArgumentException::class.java) {
            requireAuthoritativeFileSize(null, "report.pdf")
        }
        assertTrue(error.message.orEmpty().contains("report.pdf"))
        assertTrue(error.message.orEmpty().contains("size"))
    }

    @Test
    fun `negative size is rejected`() {
        assertThrows(IllegalArgumentException::class.java) {
            requireAuthoritativeFileSize(-1L, "report.pdf")
        }
    }

    @Test
    fun `a reported zero remains a real empty file`() {
        assertEquals(0L, requireAuthoritativeFileSize(0L, "empty.txt"))
    }

    @Test
    fun `a reported positive size is preserved`() {
        assertEquals(42L, requireAuthoritativeFileSize(42L, "report.pdf"))
    }
}
