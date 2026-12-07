package cc.westness.redstart

internal data class SaveScheduleRequest(
    val id: String?,
    val name: String,
    val prompt: String,
    val cronExpr: String,
    val agentId: String?,
    val cwd: String,
    val reuseSession: Boolean,
    val enabled: Boolean,
)

internal enum class ScheduleFrequency(val label: String) {
    INTERVAL("Interval"),
    DAILY("Daily"),
    WEEKLY("Weekly"),
    MONTHLY("Monthly"),
    CUSTOM("Custom"),
}

internal val SCHEDULE_INTERVAL_OPTIONS = listOf(
    "5m" to "*/5 * * * *",
    "15m" to "*/15 * * * *",
    "30m" to "*/30 * * * *",
    "1h" to "0 * * * *",
    "2h" to "0 */2 * * *",
    "4h" to "0 */4 * * *",
    "6h" to "0 */6 * * *",
    "12h" to "0 */12 * * *",
)

private val SCHEDULE_INTERVAL_LABELS = mapOf(
    "*/5 * * * *" to "Every 5 minutes",
    "*/15 * * * *" to "Every 15 minutes",
    "*/30 * * * *" to "Every 30 minutes",
    "0 * * * *" to "Every hour",
    "0 */2 * * *" to "Every 2 hours",
    "0 */4 * * *" to "Every 4 hours",
    "0 */6 * * *" to "Every 6 hours",
    "0 */12 * * *" to "Every 12 hours",
)

private val DAY_SHORT_NAMES = arrayOf("Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat")

internal data class ScheduleBuilderState(
    val frequency: ScheduleFrequency = ScheduleFrequency.WEEKLY,
    val intervalCron: String = "*/30 * * * *",
    val hour: Int = 8,
    val minute: Int = 0,
    val daysOfWeek: Set<Int> = setOf(1, 2, 3, 4, 5),
    val dayOfMonth: Int = 1,
    val customCron: String = "0 8 * * 1-5",
) {
    fun toCronExpr(): String = when (frequency) {
        ScheduleFrequency.INTERVAL -> intervalCron
        ScheduleFrequency.DAILY -> "$minute $hour * * *"
        ScheduleFrequency.WEEKLY -> "$minute $hour * * ${encodeDowField(daysOfWeek)}"
        ScheduleFrequency.MONTHLY -> "$minute $hour $dayOfMonth * *"
        ScheduleFrequency.CUSTOM -> customCron.trim()
    }

    fun describeHuman(): String = when (frequency) {
        ScheduleFrequency.INTERVAL -> SCHEDULE_INTERVAL_LABELS[intervalCron] ?: intervalCron
        ScheduleFrequency.DAILY -> "Every day at ${formatClock12h(hour, minute)}"
        ScheduleFrequency.WEEKLY -> "${describeDaySet(daysOfWeek)} at ${formatClock12h(hour, minute)}"
        ScheduleFrequency.MONTHLY -> "Monthly on the ${ordinalDay(dayOfMonth)} at ${formatClock12h(hour, minute)}"
        ScheduleFrequency.CUSTOM -> describeCronHuman(customCron) ?: "Custom cron (local time)"
    }
}

internal fun formatClock12h(hour: Int, minute: Int): String {
    val suffix = if (hour >= 12) "PM" else "AM"
    val h12 = if (hour % 12 == 0) 12 else hour % 12
    val mm = minute.toString().padStart(2, '0')
    return "$h12:$mm $suffix"
}

private fun ordinalDay(day: Int): String {
    val mod100 = day % 100
    val suffix = if (mod100 in 11..13) {
        "th"
    } else {
        when (day % 10) {
            1 -> "st"
            2 -> "nd"
            3 -> "rd"
            else -> "th"
        }
    }
    return "$day$suffix"
}

private fun encodeDowField(days: Set<Int>): String {
    val sorted = days.sorted()
    if (sorted.isEmpty() || sorted.size == 7) return "*"
    val ranges = mutableListOf<String>()
    var start = sorted.first()
    var prev = start
    for (i in 1 until sorted.size) {
        val cur = sorted[i]
        if (cur == prev + 1) {
            prev = cur
        } else {
            ranges.add(if (start == prev) "$start" else "$start-$prev")
            start = cur
            prev = cur
        }
    }
    ranges.add(if (start == prev) "$start" else "$start-$prev")
    return ranges.joinToString(",")
}

private fun parseDowField(raw: String): Set<Int>? {
    val out = sortedSetOf<Int>()
    for (seg in raw.split(',')) {
        val part = seg.trim()
        if ('-' in part) {
            val bounds = part.split('-')
            if (bounds.size != 2) return null
            val a = bounds[0].toIntOrNull() ?: return null
            val b = bounds[1].toIntOrNull() ?: return null
            if (a !in 0..7 || b !in 0..7 || a > b) return null
            for (d in a..b) out.add(if (d == 7) 0 else d)
        } else {
            val d = part.toIntOrNull() ?: return null
            if (d !in 0..7) return null
            out.add(if (d == 7) 0 else d)
        }
    }
    return out.takeIf { it.isNotEmpty() }
}

private fun describeDaySet(days: Set<Int>): String {
    val sorted = days.sorted()
    return when {
        sorted.isEmpty() || sorted.size == 7 -> "Every day"
        sorted == listOf(1, 2, 3, 4, 5) -> "Weekdays"
        sorted == listOf(0, 6) -> "Weekends"
        else -> sorted.joinToString(", ") { DAY_SHORT_NAMES[it] }
    }
}

private fun expandCronAlias(raw: String): String = when (raw.trim().lowercase()) {
    "@hourly" -> "0 * * * *"
    "@daily", "@midnight" -> "0 0 * * *"
    "@weekly" -> "0 0 * * 0"
    "@monthly" -> "0 0 1 * *"
    else -> raw.trim()
}

private fun parseClockSchedule(
    parts: List<String>,
    expr: String,
): ScheduleBuilderState? {
    if (parts.size != 5 || parts[3] != "*") return null
    val min = parts[0].toIntOrNull()?.takeIf { it in 0..59 } ?: return null
    val hour = parts[1].toIntOrNull()?.takeIf { it in 0..23 } ?: return null
    val dom = parts[2]
    val dow = parts[4]
    return when {
        dom == "*" && dow == "*" ->
            ScheduleBuilderState(ScheduleFrequency.DAILY, hour = hour, minute = min, customCron = expr)
        dom == "*" -> parseDowField(dow)?.let { parsedDows ->
            ScheduleBuilderState(
                frequency = ScheduleFrequency.WEEKLY,
                hour = hour,
                minute = min,
                daysOfWeek = parsedDows,
                customCron = expr,
            )
        }
        dow == "*" -> dom.toIntOrNull()?.takeIf { it in 1..31 }?.let { domNum ->
            ScheduleBuilderState(
                frequency = ScheduleFrequency.MONTHLY,
                hour = hour,
                minute = min,
                dayOfMonth = domNum,
                customCron = expr,
            )
        }
        else -> null
    }
}

internal fun parseCronToScheduleBuilder(rawExpr: String): ScheduleBuilderState {
    val expr = expandCronAlias(rawExpr)
    if (expr in SCHEDULE_INTERVAL_LABELS) {
        return ScheduleBuilderState(
            frequency = ScheduleFrequency.INTERVAL,
            intervalCron = expr,
            customCron = expr,
        )
    }
    val parts = expr.split(Regex("\\s+"))
    return parseClockSchedule(parts, expr) ?: ScheduleBuilderState(
        frequency = ScheduleFrequency.CUSTOM,
        customCron = rawExpr.trim().ifEmpty { "0 8 * * 1-5" },
    )
}

internal fun describeCronHuman(rawExpr: String): String? {
    val parsed = parseCronToScheduleBuilder(rawExpr)
    return if (parsed.frequency == ScheduleFrequency.CUSTOM) null else parsed.describeHuman()
}
