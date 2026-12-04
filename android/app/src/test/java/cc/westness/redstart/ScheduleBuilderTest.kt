package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ScheduleBuilderTest {

    @Test
    fun roundTripsIntervalDailyWeeklyAndMonthlyCronExpressions() {
        val interval = parseCronToScheduleBuilder("*/15 * * * *")
        assertEquals(ScheduleFrequency.INTERVAL, interval.frequency)
        assertEquals("*/15 * * * *", interval.toCronExpr())
        assertEquals("Every 15 minutes", interval.describeHuman())

        val daily = parseCronToScheduleBuilder("30 7 * * *")
        assertEquals(ScheduleFrequency.DAILY, daily.frequency)
        assertEquals("30 7 * * *", daily.toCronExpr())
        assertEquals("Every day at 7:30 AM", daily.describeHuman())

        val weekly = parseCronToScheduleBuilder("0 8 * * 1-5")
        assertEquals(ScheduleFrequency.WEEKLY, weekly.frequency)
        assertEquals(setOf(1, 2, 3, 4, 5), weekly.daysOfWeek)
        assertEquals("0 8 * * 1-5", weekly.toCronExpr())
        assertEquals("Weekdays at 8:00 AM", weekly.describeHuman())

        val customDays = ScheduleBuilderState(
            frequency = ScheduleFrequency.WEEKLY,
            hour = 18,
            minute = 15,
            daysOfWeek = setOf(1, 3, 5),
        )
        assertEquals("15 18 * * 1,3,5", customDays.toCronExpr())
        assertEquals("Mon, Wed, Fri at 6:15 PM", customDays.describeHuman())

        val monthly = parseCronToScheduleBuilder("0 9 15 * *")
        assertEquals(ScheduleFrequency.MONTHLY, monthly.frequency)
        assertEquals(15, monthly.dayOfMonth)
        assertEquals("0 9 15 * *", monthly.toCronExpr())
        assertEquals("Monthly on the 15th at 9:00 AM", monthly.describeHuman())
    }

    @Test
    fun expandsCronAliasesAndFallsBackToCustomForComplexExpressions() {
        val hourly = parseCronToScheduleBuilder("@hourly")
        assertEquals(ScheduleFrequency.INTERVAL, hourly.frequency)
        assertEquals("0 * * * *", hourly.toCronExpr())

        val exotic = parseCronToScheduleBuilder("0 9,17 * 1,6 *")
        assertEquals(ScheduleFrequency.CUSTOM, exotic.frequency)
        assertEquals("0 9,17 * 1,6 *", exotic.toCronExpr())
        assertNull(describeCronHuman("0 9,17 * 1,6 *"))
    }
}
