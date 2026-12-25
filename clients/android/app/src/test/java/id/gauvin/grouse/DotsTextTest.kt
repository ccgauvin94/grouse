package id.gauvin.grouse

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Test

/** The live ellipsis must never change the text's measured width: whichever tick is
 *  shown, it is three dot cells — the trailing ones transparent until the ramp reaches
 *  them. Appending "." / ".." / "..." inside the label made a chip label near the wrap
 *  boundary flip between one and two lines every 900 ms tick and bounce the chip
 *  (gh#144). */
class DotsTextTest {
    @Test fun alwaysThreeDotCells() {
        for (shown in 1..3) assertEquals("...", dotsText(shown).text)
    }

    @Test fun onlyTheShownDotsArePainted() {
        for (shown in 1..3) {
            val transparent = dotsText(shown).spanStyles.sumOf { it.end - it.start }
            assertEquals(3 - shown, transparent)
        }
    }
}
