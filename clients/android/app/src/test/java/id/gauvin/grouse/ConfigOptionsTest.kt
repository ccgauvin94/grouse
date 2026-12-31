// SPDX-License-Identifier: AGPL-3.0-or-later

package id.gauvin.grouse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.grouse_core.ConfigOption as CoreConfigOption

class ConfigOptionsTest {

    private fun option(
        id: String,
        value: String,
        choices: List<Choice> = listOf(Choice("a", "A"), Choice("b", "B")),
        kind: String = "unknown",
    ) = ConfigOption(id, id.replaceFirstChar { it.uppercase() }, value, choices, kind)

    @Test
    fun `core boolean mapping retains kind value and name`() {
        val coreOption = CoreConfigOption(
            id = "verbose",
            value = "true",
            name = "Verbose",
            kind = "boolean",
            choices = emptyList(),
        )
        val mapped = coreOption.toApp()
        assertEquals("verbose", mapped.id)
        assertEquals("Verbose", mapped.name)
        assertEquals("true", mapped.currentValue)
        assertEquals("boolean", mapped.kind)
        assertTrue(mapped.booleanValue())
    }

    @Test
    fun `core snapshots replace the previous chat options`() {
        var visible = listOf(
            option("provider", "openai", kind = "select"),
            option("verbose", "false", choices = emptyList(), kind = "boolean"),
        )
        val snapshot = coreConfigSnapshot(
            listOf(
                CoreConfigOption(
                    id = "model",
                    value = "m-b",
                    name = "Model",
                    kind = "select",
                    choices = emptyList(),
                ),
            ),
        )
        visible = snapshot
        assertEquals(listOf("model"), visible.map { it.id })
        assertEquals("select", visible.single().kind)
        assertTrue(coreConfigSnapshot(emptyList()).isEmpty())
    }

    @Test
    fun `boolean values are read as strings without inventing choices`() {
        assertTrue(option("verbose", "true", choices = emptyList(), kind = "boolean").booleanValue())
        assertFalse(option("verbose", "false", choices = emptyList(), kind = "boolean").booleanValue())
        assertFalse(option("verbose", "", choices = emptyList(), kind = "boolean").booleanValue())
    }

    @Test
    fun `only established global select options are eligible for default persistence`() {
        assertTrue(shouldPersistConfigOption("provider", "select"))
        assertTrue(shouldPersistConfigOption("thinking_effort", "unknown"))
        assertFalse(shouldPersistConfigOption("verbose", "boolean"))
        assertFalse(shouldPersistConfigOption("provider", "boolean"))
        assertFalse(shouldPersistConfigOption("verbose", "unknown"))
        assertFalse(shouldPersistConfigOption("provider", "future-kind"))
    }
}
