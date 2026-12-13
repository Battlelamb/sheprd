package org.sheprd.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class Simulator(val id: String, val pane: String, val label: String, val ios: Boolean, val managed: Boolean = false) {
    val platform get() = if (ios) "iOS Simulator" else "Android Emulator"
}

@Serializable
data class DeviceRequest(val session: String, val pane: String, val frame: Long, val action: DeviceAction) {
    override fun toString() = "DeviceRequest(private)"
}

@Serializable
data class DeviceAction(
    val kind: String, val x: Int? = null, val y: Int? = null,
    @SerialName("end_x") val endX: Int? = null, @SerialName("end_y") val endY: Int? = null,
    val text: String? = null,
) {
    override fun toString() = "DeviceAction($kind)"

    companion object {
        // Both points must be inside the displayed image. Ignore letterbox touches.
        fun gesture(x: Float, y: Float, endX: Float, endY: Float, moved: Boolean): DeviceAction? {
            if (listOf(x, y, endX, endY).any { it !in 0f..1f }) return null
            fun point(n: Float) = (n * 9999).toInt()
            if (!moved) return DeviceAction("tap", point(x), point(y))
            if (point(x) == point(endX) && point(y) == point(endY)) return null
            return DeviceAction("swipe", point(x), point(y), point(endX), point(endY))
        }
    }
}

fun Simulator.canType(value: String) = value.isNotEmpty() && value.toByteArray().size <= 512 &&
    value.none(Char::isISOControl) && (ios || value.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it in " ._-@" })
