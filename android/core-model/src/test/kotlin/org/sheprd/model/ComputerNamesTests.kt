package org.sheprd.model

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ComputerNamesTests {
    private fun computer(device: String, name: String, digit: Char) =
        Computer(device, name, emptyList(), Fingerprint("$digit".repeat(64)))

    @Test
    fun aComputerGoesByItsName() {
        val computers = listOf(computer("a", "studio", '1'), computer("b", "laptop", '2'))
        assertEquals("laptop", computers.displayName(forDevice = "b"))
    }

    @Test
    fun sameNamedComputersShowTheStartOfTheirFingerprint() {
        val computers = listOf(computer("a", "studio", '1'), computer("b", "studio", '2'))
        assertEquals("studio (11111111)", computers.displayName(forDevice = "a"))
        assertEquals("studio (22222222)", computers.displayName(forDevice = "b"))
    }

    @Test
    fun anUnknownDeviceHasNoName() {
        assertNull(listOf(computer("a", "studio", '1')).displayName(forDevice = "z"))
    }
}
