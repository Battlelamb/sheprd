package org.sheprd.model

import org.junit.Assert.*
import org.junit.Test

class LiveDeviceTests {
    @Test fun absentCapabilitiesAndExplicitTarget() {
        val old = SheprdJson.decodeFromString<Home>("""{"computer":"Mac","fingerprint":"a","connected":true,"waiting":0}""")
        assertTrue(old.simulators.isEmpty())
        val device = SheprdJson.decodeFromString<Simulator>("""{"id":"one","label":"Pixel","ios":false,"pane":"p"}""")
        assertFalse(device.managed)
        assertTrue(device.canType("Cedar 1"))
        assertFalse(device.canType("test;command"))
        assertFalse(device.canType("x".repeat(513)))
    }

    @Test fun oneBoundedGestureAndNoRawTextInDiagnostics() {
        assertNull(DeviceAction.gesture(-0.2f, 0f, 1f, 1f, true))
        assertNull(DeviceAction.gesture(0f, 0f, 1f, 1.01f, true))
        val action = DeviceAction.gesture(0f, 1f, 1f, 0f, true)!!
        assertEquals("""{"kind":"swipe","x":0,"y":9999,"end_x":9999,"end_y":0}""",
            SheprdJson.encodeToString(DeviceAction.serializer(), action))
        assertFalse(DeviceAction("insert", text = "sensitive").toString().contains("sensitive"))
    }
}
