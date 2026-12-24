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
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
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

// Obsidian / Alabaster Studio design tokens (deep canvas -> quiet chrome -> elevated surface -> tonal fill)
private val FlameDark = Color(0xFFDD633A)
private val EmberDark = Color(0xFFF09B7D)
private val Slate950 = Color(0xFF14171D)
private val Slate900 = Color(0xFF181C23)
private val Slate850 = Color(0xFF1D222B)
private val Slate800 = Color(0xFF242A36)
private val Slate600 = Color(0xFF363E4E)
private val Slate400 = Color(0xFF858F9F)
private val Slate100 = Color(0xFFD4DAE6)
private val Slate50 = Color(0xFFF8F9FB)

private val FlameLight = Color(0xFFCC5229)
private val EmberLight = Color(0xFFB9441C)
private val Slate500 = Color(0xFF5D6676)
private val Slate200 = Color(0xFFE5E8EF)
private val Slate300 = Color(0xFFCFD5E0)

@Immutable
data class RedstartTokens(
    val chromeSurface: Color,
    val elevatedSurface: Color,
    val tonalFill: Color,
    val hoverWash: Color,
    val hairlineColor: Color,
    val okText: Color,
    val warnText: Color,
    val cautionText: Color,
    val errText: Color,
    val infoText: Color,
    val purpleText: Color,
    val folderIcon: Color,
    val hairlineWidth: Dp = 0.75.dp,
    val readingMaxWidth: Dp = 820.dp,
)

private val RedstartDarkTokens = RedstartTokens(
    chromeSurface = Slate900,
    elevatedSurface = Slate850,
    tonalFill = Slate800,
    hoverWash = Color(0x0FFFFFFF),
    hairlineColor = Color(0x11FFFFFF),
    okText = Color(0xFF4ADE80),
    warnText = Color(0xFFFBBF24),
    cautionText = Color(0xFFFB923C),
    errText = Color(0xFFF87171),
    infoText = Color(0xFF38BDF8),
    purpleText = Color(0xFFC084FC),
    folderIcon = Color(0xFFE2A74E),
)

private val RedstartLightTokens = RedstartTokens(
    chromeSurface = Color(0xFFF2F4F7),
    elevatedSurface = Color.White,
    tonalFill = Color(0xFFEBEEF3),
    hoverWash = Color(0x0B0F172A),
    hairlineColor = Color(0x130F172A),
    okText = Color(0xFF166534),
    warnText = Color(0xFF92400E),
    cautionText = Color(0xFF9A3412),
    errText = Color(0xFFB91C1C),
    infoText = Color(0xFF0369A1),
    purpleText = Color(0xFF7E22CE),
    folderIcon = Color(0xFFB45309),
)

val LocalRedstartTokens = staticCompositionLocalOf { RedstartDarkTokens }

private val RedstartDarkColors = darkColorScheme(
    primary = FlameDark,
    onPrimary = Color(0xFF14171D),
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
    surfaceContainer = Slate850,
    surfaceContainerHigh = Slate800,
    outline = Slate600,
    outlineVariant = Color(0xFF282E3B),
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
    onBackground = Color(0xFF1F242D),
    surface = Color.White,
    onSurface = Color(0xFF1F242D),
    surfaceVariant = Color(0xFFEBEEF3),
    onSurfaceVariant = Slate500,
    surfaceContainer = Color(0xFFF2F4F7),
    surfaceContainerHigh = Color(0xFFEBEEF3),
    outline = Slate300,
    outlineVariant = Slate200,
    error = Color(0xFFC53030),
    errorContainer = Color(0xFFFDE8E8),
    onErrorContainer = Color(0xFF7F1D1D),
)

private val RedstartShapes = Shapes(
    small = RoundedCornerShape(6.dp),
    medium = RoundedCornerShape(10.dp),
    large = RoundedCornerShape(14.dp),
    extraLarge = RoundedCornerShape(18.dp),
)

private val RedstartTypography = Typography().let { base ->
    base.copy(
        displayLarge = base.displayLarge.copy(fontFamily = RedstartSansFontFamily),
        displayMedium = base.displayMedium.copy(fontFamily = RedstartSansFontFamily),
        displaySmall = base.displaySmall.copy(fontFamily = RedstartSansFontFamily),
        headlineLarge = base.headlineLarge.copy(fontFamily = RedstartSansFontFamily),
        headlineMedium = base.headlineMedium.copy(fontFamily = RedstartSansFontFamily),
        headlineSmall = base.headlineSmall.copy(fontFamily = RedstartSansFontFamily),
        titleLarge = base.titleLarge.copy(fontFamily = RedstartSansFontFamily),
        titleMedium = TextStyle(
            fontFamily = RedstartSansFontFamily,
            fontWeight = FontWeight.SemiBold,
            fontSize = 17.sp,
            lineHeight = 22.sp,
            letterSpacing = (-0.1).sp,
        ),
        titleSmall = base.titleSmall.copy(fontFamily = RedstartSansFontFamily),
        bodyLarge = TextStyle(
            fontFamily = RedstartSansFontFamily,
            fontWeight = FontWeight.Normal,
            fontSize = 16.sp,
            lineHeight = 23.sp,
        ),
        bodyMedium = TextStyle(
            fontFamily = RedstartSansFontFamily,
            fontWeight = FontWeight.Normal,
            fontSize = 15.sp,
            lineHeight = 22.sp,
        ),
        bodySmall = TextStyle(
            fontFamily = RedstartSansFontFamily,
            fontWeight = FontWeight.Normal,
            fontSize = 13.sp,
            lineHeight = 18.sp,
        ),
        labelLarge = base.labelLarge.copy(fontFamily = RedstartSansFontFamily),
        labelMedium = TextStyle(
            fontFamily = RedstartSansFontFamily,
            fontWeight = FontWeight.SemiBold,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            letterSpacing = 0.2.sp,
        ),
        labelSmall = TextStyle(
            fontFamily = RedstartSansFontFamily,
            fontWeight = FontWeight.Medium,
            fontSize = 11.sp,
            lineHeight = 14.sp,
        ),
    )
}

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
    chatFontPreference: ChatFontPreference = ChatFontPreference.SERIF,
    chatTextSizePreference: ChatTextSizePreference = ChatTextSizePreference.MEDIUM,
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

    val tokens = if (darkTheme) RedstartDarkTokens else RedstartLightTokens
    val chatTypography = chatTypographyFor(chatFontPreference, chatTextSizePreference)
    CompositionLocalProvider(
        LocalRedstartTokens provides tokens,
        LocalChatTypography provides chatTypography,
    ) {
        MaterialTheme(
            colorScheme = redstartColorScheme(darkTheme = darkTheme, agentId = agentId),
            shapes = RedstartShapes,
            typography = RedstartTypography,
            content = content,
        )
    }
}
