package cc.westness.redstart.ui.theme

import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.text.ExperimentalTextApi
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import cc.westness.redstart.R

enum class ChatFontPreference(val displayLabel: String) {
    SANS("Sans"),
    SERIF("Serif"),
    MONO("Mono");

    companion object {
        fun fromStored(value: String?): ChatFontPreference =
            entries.firstOrNull { it.name.equals(value?.trim(), ignoreCase = true) } ?: SERIF
    }
}

enum class ChatTextSizePreference(val displayLabel: String) {
    SMALL("Small"),
    MEDIUM("Medium"),
    LARGE("Large");

    companion object {
        fun fromStored(value: String?): ChatTextSizePreference =
            entries.firstOrNull { it.name.equals(value?.trim(), ignoreCase = true) } ?: MEDIUM
    }
}

@OptIn(ExperimentalTextApi::class)
private fun variableFont(
    resId: Int,
    weight: FontWeight,
    style: FontStyle = FontStyle.Normal,
): Font = Font(
    resId = resId,
    weight = weight,
    style = style,
    variationSettings = FontVariation.Settings(
        weight = weight,
        style = style,
    ),
)

/** Vendored Inter variable font (SIL OFL 1.1) for UI chrome and Sans chat prose. */
val RedstartSansFontFamily: FontFamily = FontFamily(
    variableFont(R.font.inter_variable, FontWeight.Normal),
    variableFont(R.font.inter_variable, FontWeight.Medium),
    variableFont(R.font.inter_variable, FontWeight.SemiBold),
    variableFont(R.font.inter_variable, FontWeight.Bold),
    variableFont(R.font.inter_variable_italic, FontWeight.Normal, FontStyle.Italic),
    variableFont(R.font.inter_variable_italic, FontWeight.Bold, FontStyle.Italic),
)

/** Vendored Literata variable font (SIL OFL 1.1) for Serif editorial chat prose. */
val RedstartSerifFontFamily: FontFamily = FontFamily(
    variableFont(R.font.literata_variable, FontWeight.Normal),
    variableFont(R.font.literata_variable, FontWeight.Medium),
    variableFont(R.font.literata_variable, FontWeight.SemiBold),
    variableFont(R.font.literata_variable, FontWeight.Bold),
    variableFont(R.font.literata_variable_italic, FontWeight.Normal, FontStyle.Italic),
    variableFont(R.font.literata_variable_italic, FontWeight.Bold, FontStyle.Italic),
)

/** Vendored GitHub Monaspace Neon variable font (SIL OFL 1.1) for code, diffs, and Mono chat. */
val RedstartMonoFontFamily: FontFamily = FontFamily(
    variableFont(R.font.monaspace_neon_variable, FontWeight.Normal),
    variableFont(R.font.monaspace_neon_variable, FontWeight.Medium),
    variableFont(R.font.monaspace_neon_variable, FontWeight.SemiBold),
    variableFont(R.font.monaspace_neon_variable, FontWeight.Bold),
)

@Immutable
data class ChatTypographyTokens(
    val fontPreference: ChatFontPreference,
    val sizePreference: ChatTextSizePreference,
    val bodyStyle: TextStyle,
    val userBodyStyle: TextStyle,
    val codeStyle: TextStyle,
    val tableCellStyle: TextStyle,
    val codeFontFamily: FontFamily = RedstartMonoFontFamily,
)

@Immutable
data class AppearancePreferencesUi(
    val theme: ThemePreference = ThemePreference.SYSTEM,
    val chatFont: ChatFontPreference = ChatFontPreference.SERIF,
    val chatTextSize: ChatTextSizePreference = ChatTextSizePreference.MEDIUM,
    val onThemeChange: (ThemePreference) -> Unit = {},
    val onChatFontChange: (ChatFontPreference) -> Unit = {},
    val onChatTextSizeChange: (ChatTextSizePreference) -> Unit = {},
)

@Suppress("MagicNumber")
fun chatTypographyFor(
    font: ChatFontPreference,
    size: ChatTextSizePreference,
): ChatTypographyTokens {
    val bodySizeSp = when (size) {
        ChatTextSizePreference.SMALL -> 13.5f
        ChatTextSizePreference.MEDIUM -> 15.0f
        ChatTextSizePreference.LARGE -> 17.0f
    }
    val codeSizeSp = when (size) {
        ChatTextSizePreference.SMALL -> 12.0f
        ChatTextSizePreference.MEDIUM -> 13.0f
        ChatTextSizePreference.LARGE -> 14.5f
    }
    val lineHeightMultiplier = when (font) {
        ChatFontPreference.SANS -> 1.48f
        ChatFontPreference.SERIF -> 1.58f
        ChatFontPreference.MONO -> 1.48f
    }
    val bodyFontFamily = when (font) {
        ChatFontPreference.SANS -> RedstartSansFontFamily
        ChatFontPreference.SERIF -> RedstartSerifFontFamily
        ChatFontPreference.MONO -> RedstartMonoFontFamily
    }
    val bodyFeatures = if (font == ChatFontPreference.MONO) "calt" else null
    val userFontFamily = if (font == ChatFontPreference.MONO) RedstartMonoFontFamily else RedstartSansFontFamily
    return ChatTypographyTokens(
        fontPreference = font,
        sizePreference = size,
        bodyStyle = TextStyle(
            fontFamily = bodyFontFamily,
            fontWeight = FontWeight.Normal,
            fontSize = bodySizeSp.sp,
            lineHeight = (bodySizeSp * lineHeightMultiplier).sp,
            fontFeatureSettings = bodyFeatures,
        ),
        userBodyStyle = TextStyle(
            fontFamily = userFontFamily,
            fontWeight = FontWeight.Normal,
            fontSize = bodySizeSp.sp,
            lineHeight = (bodySizeSp * 1.48f).sp,
            fontFeatureSettings = bodyFeatures,
        ),
        codeStyle = TextStyle(
            fontFamily = RedstartMonoFontFamily,
            fontWeight = FontWeight.Normal,
            fontSize = codeSizeSp.sp,
            lineHeight = (codeSizeSp * 1.42f).sp,
            fontFeatureSettings = "calt, liga",
        ),
        tableCellStyle = TextStyle(
            fontFamily = RedstartSansFontFamily,
            fontWeight = FontWeight.Normal,
            fontSize = codeSizeSp.sp,
            lineHeight = (codeSizeSp * 1.38f).sp,
            fontFeatureSettings = "tnum",
        ),
        codeFontFamily = RedstartMonoFontFamily,
    )
}

val LocalChatTypography = staticCompositionLocalOf {
    chatTypographyFor(ChatFontPreference.SERIF, ChatTextSizePreference.MEDIUM)
}
