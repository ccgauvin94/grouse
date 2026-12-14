// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import id.gauvin.grouse.ConnectionManager.Companion.shouldPersistProjectsCache
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The persisted projects cache (grouse#43 cause 2).
 *
 * The cache is the drawer's cold-start seed, so whatever lands in it survives a
 * restart. Before the guard, a single empty reply (a peer's list, or the core's
 * `"null"` shape) persisted unconditionally and the drawer launched empty until
 * a good reply arrived. The rule: never overwrite a non-empty cache with an
 * empty reply while projects are already on screen. The live list is unaffected
 * — it still takes every reply.
 */
class ProjectsCacheTest {

    private fun p(name: String) = ProjectInfo(id = name, name = name, description = "")

    @Test
    fun `a non-empty reply always persists`() {
        assertTrue(shouldPersistProjectsCache(listOf(p("a")), emptyList()))
        assertTrue(shouldPersistProjectsCache(listOf(p("a")), listOf(p("b"))))
    }

    @Test
    fun `an empty reply does not overwrite a shown list`() {
        // The drawer-emptying case: projects on screen, bad/empty/`null` reply.
        assertFalse(shouldPersistProjectsCache(emptyList(), listOf(p("a"))))
    }

    @Test
    fun `an empty reply persists only when nothing is shown`() {
        // A server that genuinely has no projects: persisting the empty list is
        // correct (and there is no non-empty cache left to protect).
        assertTrue(shouldPersistProjectsCache(emptyList(), emptyList()))
    }
}
