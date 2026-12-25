package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Test

/** The breakdown reconciles with the donut's provider-billed count: the gap is the billed
 *  total minus goose's estimate when the provider billed more (the provider also counts the
 *  thinking it replays — gh#143), and zero when there is nothing to reconcile. */
class ContextGapTest {
    @Test fun theProviderBilledGapIsWhatTheEstimateDoesNotCount() {
        assertEquals(74_000, contextBilledGap(286_000, 212_000L))
    }

    @Test fun anEstimateAtOrAboveTheBilledTotalShowsNoGap() {
        assertEquals(0, contextBilledGap(212_000, 212_000L))
        assertEquals(0, contextBilledGap(200_000, 212_000L))
    }

    @Test fun noUsageReadingYetShowsNoGap() {
        assertEquals(0, contextBilledGap(null, 212_000L))
        assertEquals(0, contextBilledGap(0, 212_000L))
    }
}
