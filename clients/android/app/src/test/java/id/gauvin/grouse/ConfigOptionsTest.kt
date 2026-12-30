// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Test

class ConfigOptionsTest {

    private fun option(
        id: String,
        value: String,
        choices: List<Choice> = listOf(Choice("a", "A"), Choice("b", "B")),
    ) = ConfigOption(id, id.replaceFirstChar { it.uppercase() }, value, choices)

    @Test
    fun `an authoritative empty response clears the previous picker state`() {
        val previous = listOf(option("provider", "openai"), option("model", "gpt-4o"))
        assertEquals(emptyList<ConfigOption>(), configOptionsAfterResponse(previous, emptyList()))
    }

    @Test
    fun `a partial non-empty response merges without dropping siblings`() {
        val previous = listOf(option("provider", "openai"), option("model", "gpt-4o"), option("mode", "auto"))
        val updated = configOptionsAfterResponse(
            previous,
            listOf(option("model", "gpt-4o-mini", choices = emptyList())),
        )
        assertEquals(listOf("openai", "gpt-4o-mini", "auto"), updated.map { it.currentValue })
        assertEquals(previous[1].choices, updated[1].choices)
    }

    @Test
    fun `a new option is added without replacing existing choices`() {
        val previous = listOf(option("provider", "openai"))
        val updated = configOptionsAfterResponse(previous, listOf(option("model", "gpt-4o")))
        assertEquals(listOf("provider", "model"), updated.map { it.id })
        assertEquals(previous[0].choices, updated[0].choices)
    }
}
