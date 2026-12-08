package cc.westness.redstart.ui.theme

import android.app.Activity
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat

enum class ThemePreference {
    SYSTEM,
    LIGHT,
    DARK;

    companion object {
        fun fromStored(value: String?): ThemePreference =
            entries.firstOrNull { it.name == value } ?: SYSTEM
    }
}

// Mist Slate Studio brand tokens (low-glare desaturated charcoal & soft light canvas)
private val FlameDark = Color(0xFFDD633A)
private val EmberDark = Color(0xFFF09B7D)
private val Slate950 = Color(0xFF1A1E26)
private val Slate900 = Color(0xFF20252F)
private val Slate800 = Color(0xFF252B36)
private val Slate700 = Color(0xFF2D3442)
private val Slate600 = Color(0xFF3A4252)
private val Slate400 = Color(0xFF848E9F)
private val Slate100 = Color(0xFFCAD1DE)
private val Slate50 = Color(0xFFF6F7FA)

private val FlameLight = Color(0xFFCC5229)
private val EmberLight = Color(0xFFB9441C)
private val Slate500 = Color(0xFF5B6475)
private val Slate200 = Color(0xFFE5E9F0)
private val Slate300 = Color(0xFFD0D6E0)

private val RedstartDarkColors = darkColorScheme(
    primary = FlameDark,
    onPrimary = Color(0xFF161920),
    primaryContainer = Color(0xFF3A2422),
    onPrimaryContainer = Color(0xFFF09B7D),
    secondary = EmberDark,
    onSecondary = Slate950,
    secondaryContainer = Color(0xFF342420),
    onSecondaryContainer = Color(0xFFF2B69E),
    background = Slate950,
    onBackground = Slate100,
    surface = Slate900,
    onSurface = Slate100,
    surfaceVariant = Slate800,
    onSurfaceVariant = Slate400,
    surfaceContainer = Slate800,
    surfaceContainerHigh = Slate700,
    outline = Slate600,
    outlineVariant = Color(0xFF2E3544),
    error = Color(0xFFE88C8C),
    errorContainer = Color(0xFF3D2226),
    onErrorContainer = Color(0xFFF5C2C2),
)

private val RedstartLightColors = lightColorScheme(
    primary = FlameLight,
    onPrimary = Color.White,
    primaryContainer = Color(0xFFF9E5DE),
    onPrimaryContainer = Color(0xFF6B240C),
    secondary = EmberLight,
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFFCECE4),
    onSecondaryContainer = Color(0xFF542009),
    background = Slate50,
    onBackground = Color(0xFF262C36),
    surface = Color.White,
    onSurface = Color(0xFF262C36),
    surfaceVariant = Color(0xFFEEF1F5),
    onSurfaceVariant = Slate500,
    surfaceContainer = Color(0xFFEEF1F5),
    surfaceContainerHigh = Slate200,
    outline = Slate300,
    outlineVariant = Slate200,
    error = Color(0xFFC53030),
    errorContainer = Color(0xFFFDE8E8),
    onErrorContainer = Color(0xFF7F1D1D),
)

private val RedstartShapes = Shapes(
    small = RoundedCornerShape(4.dp),
    medium = RoundedCornerShape(6.dp),
    large = RoundedCornerShape(8.dp),
    extraLarge = RoundedCornerShape(12.dp),
)

private val RedstartTypography = Typography(
    titleMedium = TextStyle(
        fontWeight = FontWeight.SemiBold,
        fontSize = 17.sp,
        lineHeight = 22.sp,
        letterSpacing = (-0.1).sp,
    ),
    bodyMedium = TextStyle(
        fontWeight = FontWeight.Normal,
        fontSize = 15.sp,
        lineHeight = 22.sp,
    ),
    bodySmall = TextStyle(
        fontWeight = FontWeight.Normal,
        fontSize = 13.sp,
        lineHeight = 18.sp,
    ),
    labelMedium = TextStyle(
        fontWeight = FontWeight.SemiBold,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        letterSpacing = 0.2.sp,
    ),
    labelSmall = TextStyle(
        fontWeight = FontWeight.Medium,
        fontSize = 11.sp,
        lineHeight = 14.sp,
    ),
)

data class AgentBrandColors(
    val primary: Color,
    val secondary: Color,
    val container: Color,
)

private val OmpAgentBrandRegex = Regex("""(?:^|[-_:\s])omp(?:$|[-_:\s])|oh-my-pi""")

private fun isOmpAgentBrand(raw: String): Boolean = OmpAgentBrandRegex.containsMatchIn(raw)

fun agentBrandColorsFor(agentId: String?): AgentBrandColors {
    val raw = agentId?.trim()?.lowercase().orEmpty()
    return when {
        "qwen" in raw -> AgentBrandColors(Color(0xFF8B5CF6), Color(0xFFC4B5FD), Color(0xFF2E1A5C))
        "claude" in raw -> AgentBrandColors(Color(0xFFD97757), Color(0xFFF5B097), Color(0xFF4B2418))
        "codex" in raw -> AgentBrandColors(Color(0xFF10A37F), Color(0xFF5EEAD4), Color(0xFF0A3D30))
        "gemini" in raw -> AgentBrandColors(Color(0xFF4285F4), Color(0xFF7DD3FC), Color(0xFF172C54))
        "opencode" in raw -> AgentBrandColors(Color(0xFF06B6D4), Color(0xFF67E8F9), Color(0xFF0B3B46))
        "goose" in raw -> AgentBrandColors(Color(0xFFEAB308), Color(0xFFFDE047), Color(0xFF453407))
        isOmpAgentBrand(raw) -> AgentBrandColors(Color(0xFFEC4899), Color(0xFFF9A8D4), Color(0xFF4A1230))
        else -> AgentBrandColors(FlameDark, EmberDark, Color(0xFF4A1D14))
    }
}

private data class AgentAccent(
    val darkPrimary: Color,
    val darkPrimaryContainer: Color,
    val darkOnPrimaryContainer: Color,
    val lightPrimary: Color,
    val lightPrimaryContainer: Color,
    val lightOnPrimaryContainer: Color,
)

private fun agentAccentFor(agentId: String?): AgentAccent? {
    val raw = agentId?.trim()?.lowercase().orEmpty()
    if (raw.isEmpty()) return null
    return when {
        "qwen" in raw -> AgentAccent(
            darkPrimary = Color(0xFF8B5CF6),
            darkPrimaryContainer = Color(0xFF2E1A5C),
            darkOnPrimaryContainer = Color(0xFFEDE9FE),
            lightPrimary = Color(0xFF7C3AED),
            lightPrimaryContainer = Color(0xFFEDE9FE),
            lightOnPrimaryContainer = Color(0xFF3B0764),
        )
        "claude" in raw -> AgentAccent(
            darkPrimary = Color(0xFFD97757),
            darkPrimaryContainer = Color(0xFF4B2418),
            darkOnPrimaryContainer = Color(0xFFFFE0D6),
            lightPrimary = Color(0xFFC4623E),
            lightPrimaryContainer = Color(0xFFFFE8DF),
            lightOnPrimaryContainer = Color(0xFF4F1B08),
        )
        "codex" in raw -> AgentAccent(
            darkPrimary = Color(0xFF10A37F),
            darkPrimaryContainer = Color(0xFF0A3D30),
            darkOnPrimaryContainer = Color(0xFFD1FAE5),
            lightPrimary = Color(0xFF0D8A6A),
            lightPrimaryContainer = Color(0xFFD1FAE5),
            lightOnPrimaryContainer = Color(0xFF064E3B),
        )
        "gemini" in raw -> AgentAccent(
            darkPrimary = Color(0xFF4285F4),
            darkPrimaryContainer = Color(0xFF172C54),
            darkOnPrimaryContainer = Color(0xFFDBEAFE),
            lightPrimary = Color(0xFF2563EB),
            lightPrimaryContainer = Color(0xFFDBEAFE),
            lightOnPrimaryContainer = Color(0xFF1E3A8A),
        )
        "opencode" in raw -> AgentAccent(
            darkPrimary = Color(0xFF06B6D4),
            darkPrimaryContainer = Color(0xFF0B3B46),
            darkOnPrimaryContainer = Color(0xFFCFFAFE),
            lightPrimary = Color(0xFF0891B2),
            lightPrimaryContainer = Color(0xFFCFFAFE),
            lightOnPrimaryContainer = Color(0xFF164E63),
        )
        "goose" in raw -> AgentAccent(
            darkPrimary = Color(0xFFEAB308),
            darkPrimaryContainer = Color(0xFF453407),
            darkOnPrimaryContainer = Color(0xFFFEF9C3),
            lightPrimary = Color(0xFFCA8A04),
            lightPrimaryContainer = Color(0xFFFEF9C3),
            lightOnPrimaryContainer = Color(0xFF422006),
        )
        isOmpAgentBrand(raw) -> AgentAccent(
            darkPrimary = Color(0xFFEC4899),
            darkPrimaryContainer = Color(0xFF4A1230),
            darkOnPrimaryContainer = Color(0xFFFCE7F3),
            lightPrimary = Color(0xFFDB2777),
            lightPrimaryContainer = Color(0xFFFCE7F3),
            lightOnPrimaryContainer = Color(0xFF831843),
        )
        else -> null
    }
}

internal fun onPrimaryColorFor(primary: Color): Color =
    if (primary.luminance() > 0.20f) Slate950 else Color.White

internal fun redstartColorScheme(
    darkTheme: Boolean,
    agentId: String? = null,
): ColorScheme {
    val baseScheme = if (darkTheme) RedstartDarkColors else RedstartLightColors
    val brand = agentAccentFor(agentId) ?: return baseScheme
    return if (darkTheme) {
        baseScheme.copy(
            primary = brand.darkPrimary,
            onPrimary = onPrimaryColorFor(brand.darkPrimary),
            primaryContainer = brand.darkPrimaryContainer,
            onPrimaryContainer = brand.darkOnPrimaryContainer,
            secondaryContainer = brand.darkPrimaryContainer,
            onSecondaryContainer = brand.darkOnPrimaryContainer,
        )
    } else {
        baseScheme.copy(
            primary = brand.lightPrimary,
            onPrimary = onPrimaryColorFor(brand.lightPrimary),
            primaryContainer = brand.lightPrimaryContainer,
            onPrimaryContainer = brand.lightOnPrimaryContainer,
            secondaryContainer = brand.lightPrimaryContainer,
            onSecondaryContainer = brand.lightOnPrimaryContainer,
        )
    }
}

@Composable
fun RedstartTheme(
    preference: ThemePreference = ThemePreference.SYSTEM,
    agentId: String? = null,
    content: @Composable () -> Unit,
) {
    val darkTheme = when (preference) {
        ThemePreference.SYSTEM -> isSystemInDarkTheme()
        ThemePreference.LIGHT -> false
        ThemePreference.DARK -> true
    }

    val view = LocalView.current
    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as? Activity)?.window ?: return@SideEffect
            WindowCompat.getInsetsController(window, view).isAppearanceLightStatusBars = !darkTheme
            WindowCompat.getInsetsController(window, view).isAppearanceLightNavigationBars = !darkTheme
        }
    }

    MaterialTheme(
        colorScheme = redstartColorScheme(darkTheme = darkTheme, agentId = agentId),
        shapes = RedstartShapes,
        typography = RedstartTypography,
        content = content,
    )
}
