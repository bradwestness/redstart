package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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

    @Test
    fun wizardPreservesPausedFlagOnEditAndKeepsInputsOpenUntilSaveSucceeds() {
        val wizard = ScheduleWizardState(defaultCwd = "/srv/default", defaultAgentId = "qwen")
        val pausedTask = ScheduledTaskUi(
            id = "sched-paused",
            name = "Paused Audit",
            prompt = "Check repo health\nand report issues",
            cronExpr = "0 8 * * 1-5",
            agentId = "claude",
            cwd = "/srv/repo",
            reuseSession = true,
            enabled = false,
            lastRunAt = null,
            nextRunAt = null,
            lastStatus = null,
            lastSessionId = null,
            lastPreview = null,
            lastError = null,
        )

        wizard.startEdit(pausedTask)
        assertTrue(wizard.showWizard)
        assertFalse("Editing a paused task must preserve enabled=false", wizard.editingEnabled)

        wizard.cronInput = "0 8 * * 9" // invalid server cron
        var capturedReq: SaveScheduleRequest? = null
        var completeCallback: ((Boolean) -> Unit)? = null
        val started = wizard.submitSave("/srv/default") { req, onResult ->
            capturedReq = req
            completeCallback = onResult
        }
        assertTrue(started)
        assertTrue(wizard.isSaving)
        assertTrue("Wizard must remain open while async save is in flight", wizard.showWizard)
        assertEquals("Paused Audit", wizard.nameInput)
        assertEquals("Check repo health\nand report issues", wizard.promptInput)
        assertFalse("Save payload must preserve enabled=false for paused task", capturedReq!!.enabled)
        assertEquals("sched-paused", capturedReq!!.id)

        // Duplicate clicks while save is in flight are ignored.
        assertFalse(wizard.submitSave("/srv/default") { _, _ -> })

        // Server rejects invalid cron -> wizard stays open with all user inputs preserved.
        completeCallback!!.invoke(false)
        assertFalse(wizard.isSaving)
        assertTrue("Failed save must keep wizard open so user inputs are not wiped", wizard.showWizard)
        assertEquals("Check repo health\nand report issues", wizard.promptInput)
        assertEquals("0 8 * * 9", wizard.cronInput)
        assertFalse(wizard.editingEnabled)

        // Fixing the cron and succeeding closes and resets the wizard.
        wizard.cronInput = "0 8 * * 1-5"
        var secondCallback: ((Boolean) -> Unit)? = null
        assertTrue(wizard.submitSave("/srv/default") { req, onResult ->
            capturedReq = req
            secondCallback = onResult
        })
        assertFalse(capturedReq!!.enabled)
        secondCallback!!.invoke(true)
        assertFalse(wizard.isSaving)
        assertFalse(wizard.showWizard)
        assertNull(wizard.editingId)
        assertTrue("Reset after close restores default enabled=true for new tasks", wizard.editingEnabled)
        assertEquals("", wizard.promptInput)
    }

    @Test
    fun staleSaveCompletionAfterCancelDoesNotCloseNewlyOpenedWizard() {
        val wizard = ScheduleWizardState(defaultCwd = "/srv/default", defaultAgentId = null)
        wizard.startNew()
        wizard.nameInput = "First Task"
        wizard.promptInput = "First prompt"

        var staleCallback: ((Boolean) -> Unit)? = null
        assertTrue(wizard.submitSave("/srv/default") { _, onResult -> staleCallback = onResult })
        assertTrue(wizard.isSaving)

        // User cancels while save is in-flight and opens a fresh task.
        wizard.closeWizard()
        wizard.startNew()
        wizard.nameInput = "Second Task"
        wizard.promptInput = "Second prompt"

        // Late completion from the cancelled first save must not wipe or close the new wizard.
        staleCallback!!.invoke(true)
        assertTrue(wizard.showWizard)
        assertEquals("Second Task", wizard.nameInput)
        assertEquals("Second prompt", wizard.promptInput)
    }

    @Test
    fun updatingDefaultsPreservesActiveWizardEditsAndAppliesOnNextNewTask() {
        val wizard = ScheduleWizardState(defaultCwd = "/srv/initial", defaultAgentId = "qwen")
        wizard.startNew()
        wizard.nameInput = "In-Progress Draft"
        wizard.promptInput = "Check logs"
        wizard.cwdInput = "/srv/custom"

        // Background reconnect/agent refresh updates defaults while wizard is open.
        wizard.updateDefaults(cwd = "/srv/reconnected", agentId = "claude")
        assertTrue(wizard.showWizard)
        assertEquals("In-Progress Draft", wizard.nameInput)
        assertEquals("Check logs", wizard.promptInput)
        assertEquals("/srv/custom", wizard.cwdInput)
        assertEquals("qwen", wizard.selectedAgentId)

        // Closing and starting a fresh task picks up the latest defaults.
        wizard.closeWizard()
        wizard.startNew()
        assertEquals("/srv/reconnected", wizard.cwdInput)
        assertEquals("claude", wizard.selectedAgentId)
    }
}
