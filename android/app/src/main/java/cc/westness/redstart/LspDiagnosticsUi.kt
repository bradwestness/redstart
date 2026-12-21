package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.WarningAmber
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.CoreLspDiagnosticsSnapshot
import uniffi.redstart_core.CoreLspFileDiagnostics

private val LspErrorColor = Color(0xFFEF4444)
private val LspWarnColor = Color(0xFFF59E0B)

@Composable
internal fun LspWorkspaceSummaryBadges(diagnostics: CoreLspDiagnosticsSnapshot?) {
    if (diagnostics == null || !diagnostics.available) return
    val errors = diagnostics.totalErrors.toInt()
    val warnings = diagnostics.totalWarnings.toInt()
    if (errors <= 0 && warnings <= 0) return
    LspBadgePair(
        errors = errors,
        warnings = warnings,
        labelPrefix = diagnostics.serverName ?: "LSP",
    )
}

@Composable
internal fun LspFileDiagnosticBadges(fileDiag: CoreLspFileDiagnostics?) {
    if (fileDiag == null) return
    val errors = fileDiag.errors.toInt()
    val warnings = fileDiag.warnings.toInt()
    if (errors <= 0 && warnings <= 0) return
    LspBadgePair(errors = errors, warnings = warnings, labelPrefix = fileDiag.path)
}

@Composable
private fun LspBadgePair(
    errors: Int,
    warnings: Int,
    labelPrefix: String,
) {
    Row(
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (errors > 0) {
            LspSeverityBadge(
                icon = Icons.Default.ErrorOutline,
                count = errors,
                tint = LspErrorColor,
                description = "$labelPrefix: $errors errors",
            )
        }
        if (warnings > 0) {
            LspSeverityBadge(
                icon = Icons.Default.WarningAmber,
                count = warnings,
                tint = LspWarnColor,
                description = "$labelPrefix: $warnings warnings",
            )
        }
    }
}

@Composable
private fun LspSeverityBadge(
    icon: ImageVector,
    count: Int,
    tint: Color,
    description: String,
) {
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = tint.copy(alpha = 0.14f),
        border = BorderStroke(1.dp, tint.copy(alpha = 0.35f)),
        modifier = Modifier.semantics { contentDescription = description },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(12.dp),
            )
            Text(
                text = count.toString(),
                style = MaterialTheme.typography.labelSmall.copy(
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.SemiBold,
                ),
                color = tint,
            )
        }
    }
}
