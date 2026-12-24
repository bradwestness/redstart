package cc.westness.redstart

import cc.westness.redstart.ui.theme.AppearancePreferencesUi
import cc.westness.redstart.ui.theme.ChatFontPreference
import cc.westness.redstart.ui.theme.ChatTextSizePreference
import cc.westness.redstart.ui.theme.ThemePreference
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Dns
import androidx.compose.material.icons.filled.Extension
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp


@Composable
internal fun DrawerFooterDock(
    activeScheduleCount: Int,
    hostsSelected: Boolean,
    mcpSelected: Boolean,
    schedulesSelected: Boolean,
    prefsSelected: Boolean,
    onOpenHosts: () -> Unit,
    onOpenMcp: () -> Unit,
    onOpenSchedules: () -> Unit,
    onOpenPrefs: () -> Unit,
) {
    HorizontalDivider()
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        DrawerDockButton(
            icon = Icons.Default.Dns,
            label = "Hosts",
            selected = hostsSelected,
            onClick = onOpenHosts,
            modifier = Modifier.weight(1f),
        )
        DrawerDockButton(
            icon = Icons.Default.Extension,
            label = "MCP",
            selected = mcpSelected,
            onClick = onOpenMcp,
            modifier = Modifier.weight(1f),
        )
        DrawerDockButton(
            icon = Icons.Default.Schedule,
            label = if (activeScheduleCount > 0) "Tasks ($activeScheduleCount)" else "Tasks",
            selected = schedulesSelected,
            onClick = onOpenSchedules,
            modifier = Modifier.weight(1f),
        )
        DrawerDockButton(
            icon = Icons.Default.Tune,
            label = "Prefs",
            selected = prefsSelected,
            onClick = onOpenPrefs,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun DrawerDockButton(
    icon: ImageVector,
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tint = if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
    val bg = if (selected) {
        MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.45f)
    } else {
        MaterialTheme.colorScheme.surface.copy(alpha = 0f)
    }
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = bg,
        modifier = modifier
            .clip(RoundedCornerShape(10.dp))
            .clickable(onClick = onClick),
    ) {
        Column(
            modifier = Modifier.padding(vertical = 7.dp, horizontal = 4.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            Icon(imageVector = icon, contentDescription = label, tint = tint, modifier = Modifier.size(19.dp))
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall,
                color = tint,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                textAlign = TextAlign.Center,
            )
        }
    }
}

@Composable
internal fun SessionCwdBadgeRow(
    cwd: String?,
    isSelected: Boolean,
) {
    val clean = cwd?.trim().orEmpty()
    if (clean.isEmpty()) return
    val tint = if (isSelected) {
        MaterialTheme.colorScheme.onSecondaryContainer
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(
            imageVector = Icons.Default.Folder,
            contentDescription = null,
            tint = tint.copy(alpha = 0.72f),
            modifier = Modifier.size(12.dp),
        )
        Text(
            text = clean,
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = tint.copy(alpha = 0.78f),
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.StartEllipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
    }
}

@Composable
private fun <T> SegmentedPreferenceGroup(
    label: String,
    subtitle: String? = null,
    options: List<Pair<T, String>>,
    selected: T,
    onSelect: (T) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(label, style = MaterialTheme.typography.bodyLarge)
        if (!subtitle.isNullOrBlank()) {
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Surface(
            shape = RoundedCornerShape(10.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier.padding(3.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                options.forEach { (value, text) ->
                    val isSelected = selected == value
                    Surface(
                        shape = RoundedCornerShape(7.dp),
                        color = if (isSelected) {
                            MaterialTheme.colorScheme.primary
                        } else {
                            MaterialTheme.colorScheme.surface.copy(alpha = 0f)
                        },
                        modifier = Modifier
                            .weight(1f)
                            .clip(RoundedCornerShape(7.dp))
                            .semantics { this.selected = isSelected }
                            .clickable { onSelect(value) },
                    ) {
                        Text(
                            text = text,
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.SemiBold,
                            color = if (isSelected) {
                                MaterialTheme.colorScheme.onPrimary
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                            textAlign = TextAlign.Center,
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 7.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun AppearanceAndAboutSection(
    appearance: AppearancePreferencesUi,
    onOpenAbout: () -> Unit,
) {
    HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
    SegmentedPreferenceGroup(
        label = "Appearance",
        options = ThemePreference.entries.map { pref ->
            pref to pref.name.lowercase().replaceFirstChar { it.uppercase() }
        },
        selected = appearance.theme,
        onSelect = appearance.onThemeChange,
    )
    SegmentedPreferenceGroup(
        label = "Chat Font",
        subtitle = "Inter (Sans), Literata (Serif), or Monaspace Neon (Mono)",
        options = ChatFontPreference.entries.map { it to it.displayLabel },
        selected = appearance.chatFont,
        onSelect = appearance.onChatFontChange,
    )
    SegmentedPreferenceGroup(
        label = "Chat Text Size",
        subtitle = "Reading scale for chat messages on this device",
        options = ChatTextSizePreference.entries.map { it to it.displayLabel },
        selected = appearance.chatTextSize,
        onSelect = appearance.onChatTextSizeChange,
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onOpenAbout)
            .padding(horizontal = 20.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = Icons.Default.Info,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text("About Redstart", style = MaterialTheme.typography.bodyLarge)
    }
}
