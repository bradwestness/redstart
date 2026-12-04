package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val TIME_PRESETS = listOf(
    "8 AM" to (8 to 0),
    "9 AM" to (9 to 0),
    "12 PM" to (12 to 0),
    "6 PM" to (18 to 0),
)

private val DOW_BUTTONS = listOf(
    "S" to 0,
    "M" to 1,
    "T" to 2,
    "W" to 3,
    "T" to 4,
    "F" to 5,
    "S" to 6,
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ScheduleBuilderCard(
    cronExpr: String,
    onCronChange: (String) -> Unit,
) {
    var builder by remember { mutableStateOf(parseCronToScheduleBuilder(cronExpr)) }
    var showTimePicker by remember { mutableStateOf(false) }

    LaunchedEffect(cronExpr) {
        if (cronExpr.trim() != builder.toCronExpr().trim()) {
            builder = parseCronToScheduleBuilder(cronExpr)
        }
    }

    fun update(next: ScheduleBuilderState) {
        builder = next
        onCronChange(next.toCronExpr())
    }

    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                ScheduleFrequency.entries.forEach { freq ->
                    FilterChip(
                        selected = builder.frequency == freq,
                        onClick = { update(builder.copy(frequency = freq)) },
                        label = { Text(freq.label) },
                    )
                }
            }

            when (builder.frequency) {
                ScheduleFrequency.INTERVAL -> IntervalPickerSection(
                    selectedCron = builder.intervalCron,
                    onSelect = { update(builder.copy(intervalCron = it)) },
                )
                ScheduleFrequency.DAILY -> TimePickerRow(
                    hour = builder.hour,
                    minute = builder.minute,
                    onOpenPicker = { showTimePicker = true },
                    onSelectPreset = { h, m -> update(builder.copy(hour = h, minute = m)) },
                )
                ScheduleFrequency.WEEKLY -> {
                    TimePickerRow(
                        hour = builder.hour,
                        minute = builder.minute,
                        onOpenPicker = { showTimePicker = true },
                        onSelectPreset = { h, m -> update(builder.copy(hour = h, minute = m)) },
                    )
                    WeekdayPickerSection(
                        selectedDays = builder.daysOfWeek,
                        onChangeDays = { update(builder.copy(daysOfWeek = it)) },
                    )
                }
                ScheduleFrequency.MONTHLY -> {
                    TimePickerRow(
                        hour = builder.hour,
                        minute = builder.minute,
                        onOpenPicker = { showTimePicker = true },
                        onSelectPreset = { h, m -> update(builder.copy(hour = h, minute = m)) },
                    )
                    MonthlyDayGridSection(
                        selectedDay = builder.dayOfMonth,
                        onSelectDay = { update(builder.copy(dayOfMonth = it)) },
                    )
                }
                ScheduleFrequency.CUSTOM -> OutlinedTextField(
                    value = builder.customCron,
                    onValueChange = { update(builder.copy(customCron = it)) },
                    label = { Text("Cron expression (local time)") },
                    placeholder = { Text("0 8 * * 1-5") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = builder.describeHuman(),
                    style = MaterialTheme.typography.bodySmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.weight(1f),
                )
                Surface(
                    shape = RoundedCornerShape(6.dp),
                    color = MaterialTheme.colorScheme.surface,
                    border = BorderStroke(0.5.dp, MaterialTheme.colorScheme.outlineVariant),
                ) {
                    Text(
                        text = builder.toCronExpr().ifBlank { "—" },
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
            }
        }
    }

    if (showTimePicker) {
        val pickerState = rememberTimePickerState(
            initialHour = builder.hour,
            initialMinute = builder.minute,
            is24Hour = false,
        )
        AlertDialog(
            onDismissRequest = { showTimePicker = false },
            title = { Text("Select time") },
            text = { TimePicker(state = pickerState) },
            confirmButton = {
                TextButton(
                    onClick = {
                        update(builder.copy(hour = pickerState.hour, minute = pickerState.minute))
                        showTimePicker = false
                    },
                ) {
                    Text("Set")
                }
            },
            dismissButton = {
                TextButton(onClick = { showTimePicker = false }) {
                    Text("Cancel")
                }
            },
        )
    }
}

@Composable
private fun IntervalPickerSection(
    selectedCron: String,
    onSelect: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            text = "Repeat every",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            SCHEDULE_INTERVAL_OPTIONS.forEach { (label, expr) ->
                FilterChip(
                    selected = selectedCron == expr,
                    onClick = { onSelect(expr) },
                    label = { Text(label) },
                )
            }
        }
    }
}

@Composable
private fun TimePickerRow(
    hour: Int,
    minute: Int,
    onOpenPicker: () -> Unit,
    onSelectPreset: (Int, Int) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Surface(
            shape = RoundedCornerShape(10.dp),
            color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.7f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.5f)),
            modifier = Modifier.clickable(onClick = onOpenPicker),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.Schedule,
                    contentDescription = "Pick time",
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = formatClock12h(hour, minute),
                    style = MaterialTheme.typography.labelLarge.copy(fontFamily = FontFamily.Monospace),
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                )
            }
        }
        TIME_PRESETS.forEach { (label, hm) ->
            FilterChip(
                selected = hour == hm.first && minute == hm.second,
                onClick = { onSelectPreset(hm.first, hm.second) },
                label = { Text(label) },
            )
        }
    }
}

@Composable
private fun WeekdayPickerSection(
    selectedDays: Set<Int>,
    onChangeDays: (Set<Int>) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            val weekdays = setOf(1, 2, 3, 4, 5)
            val weekends = setOf(0, 6)
            val allDays = setOf(0, 1, 2, 3, 4, 5, 6)
            FilterChip(
                selected = selectedDays == weekdays,
                onClick = { onChangeDays(weekdays) },
                label = { Text("Weekdays") },
            )
            FilterChip(
                selected = selectedDays == weekends,
                onClick = { onChangeDays(weekends) },
                label = { Text("Weekends") },
            )
            FilterChip(
                selected = selectedDays == allDays,
                onClick = { onChangeDays(allDays) },
                label = { Text("Every day") },
            )
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            DOW_BUTTONS.forEach { (letter, dow) ->
                val selected = dow in selectedDays
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .weight(1f)
                        .aspectRatio(1f)
                        .clip(CircleShape)
                        .background(
                            if (selected) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.surface
                            },
                        )
                        .border(
                            1.dp,
                            if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
                            CircleShape,
                        )
                        .clickable {
                            val next = selectedDays.toMutableSet()
                            if (selected) {
                                if (next.size > 1) next.remove(dow)
                            } else {
                                next.add(dow)
                            }
                            onChangeDays(next)
                        },
                ) {
                    Text(
                        text = letter,
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = if (selected) {
                            MaterialTheme.colorScheme.onPrimary
                        } else {
                            MaterialTheme.colorScheme.onSurfaceVariant
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun MonthlyDayGridSection(
    selectedDay: Int,
    onSelectDay: (Int) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            text = "Day of month",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        for (week in 0 until 5) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                for (col in 0 until 7) {
                    val day = week * 7 + col + 1
                    if (day > 31) {
                        Spacer(modifier = Modifier.weight(1f))
                    } else {
                        val selected = day == selectedDay
                        val shape = RoundedCornerShape(8.dp)
                        Box(
                            contentAlignment = Alignment.Center,
                            modifier = Modifier
                                .weight(1f)
                                .clip(shape)
                                .background(
                                    if (selected) {
                                        MaterialTheme.colorScheme.primary
                                    } else {
                                        MaterialTheme.colorScheme.surface
                                    },
                                )
                                .border(
                                    0.8.dp,
                                    if (selected) {
                                        MaterialTheme.colorScheme.primary
                                    } else {
                                        MaterialTheme.colorScheme.outlineVariant
                                    },
                                    shape,
                                )
                                .clickable { onSelectDay(day) }
                                .padding(vertical = 7.dp),
                        ) {
                            Text(
                                text = day.toString(),
                                style = MaterialTheme.typography.labelSmall.copy(
                                    fontFamily = FontFamily.Monospace,
                                    fontSize = 11.sp,
                                ),
                                fontWeight = if (selected) FontWeight.Bold else FontWeight.Normal,
                                color = if (selected) {
                                    MaterialTheme.colorScheme.onPrimary
                                } else {
                                    MaterialTheme.colorScheme.onSurface
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}
