package org.sheprd.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Half-hour busy peaks grouped by the computer, oldest first. A gap is not idle time. */
@Serializable
data class LoadHistory(
    @SerialName("step_minutes") val stepMinutes: Int,
    @SerialName("end_ms") val endMs: Long,
    val cpu: List<Int?>,
    val memory: List<Int?>,
) {
    init {
        require(stepMinutes in 30..2880 && cpu.size == memory.size && cpu.size <= 48)
        require((cpu + memory).all { it == null || it in 0..100 })
    }

    val stepLabel: String
        get() = when (stepMinutes) {
            30 -> "30 minutes"
            1440 -> "day"
            2880 -> "2 days"
            else -> "${stepMinutes / 60} hours"
        }

    /** Desktop thresholds applied to daily peaks only, independent of the selected chart. */
    fun advice(): String {
        val recent = cpu.zip(memory).takeLast(14).filter { it.first != null && it.second != null }
        if (stepMinutes != 1440 || recent.size < 3) return "Collecting data · need 3 recorded days in the last 14."
        val processor = recent.mapNotNull { it.first }.average()
        val ram = recent.mapNotNull { it.second }.average()
        val memoryFirst = ram >= 85 || (processor < 80 && ram >= processor)
        val resource = if (memoryFirst) "Memory" else "CPU"
        val values = (if (memoryFirst) memory else cpu).takeLast(30).filterNotNull()
        val average = (if (memoryFirst) ram else processor).toInt()
        val reason = "$resource daily peaks averaged $average% over ${recent.size} of the last 14 days."
        return when {
            ram >= 85 || processor >= 80 -> {
                val action = if (memoryFirst) "Consider more RAM" else "Consider more CPU capacity"
                "$action · $reason In the last 30 days, ${values.count { it >= 90 }} of ${values.size} readings hit 90%."
            }
            average >= 65 -> "Getting tight · $reason"
            else -> "Room to grow · No upgrade indicated. $reason"
        }
    }

    companion object {
        fun demo(range: UsageRange, busy: Boolean, now: Long): LoadHistory {
            val (minutes, count) = when (range) {
                UsageRange.DAY -> 30 to 48
                UsageRange.WEEK -> 240 to 42
                UsageRange.MONTH -> 1440 to 30
                UsageRange.QUARTER -> 2880 to 45
            }
            val step = minutes * 60_000L
            fun series(base: Int, spread: Int) = List(count) { index ->
                if (index == count * 2 / 3) null else base + ((index * 17 + 7) % spread)
            }
            return LoadHistory(
                minutes, (now / step + 1) * step,
                if (busy) series(27, 66) else series(12, 31),
                if (busy) series(78, 22) else series(31, 25),
            )
        }
    }
}
