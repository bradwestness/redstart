package cc.westness.redstart

import android.content.Context
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.sp
import androidx.test.core.app.ApplicationProvider
import cc.westness.redstart.ui.theme.AppearancePreferencesUi
import cc.westness.redstart.ui.theme.ChatFontPreference
import cc.westness.redstart.ui.theme.ChatTextSizePreference
import cc.westness.redstart.ui.theme.LocalChatTypography
import cc.westness.redstart.ui.theme.RedstartMonoFontFamily
import cc.westness.redstart.ui.theme.RedstartSansFontFamily
import cc.westness.redstart.ui.theme.RedstartSerifFontFamily
import cc.westness.redstart.ui.theme.RedstartTheme
import cc.westness.redstart.ui.theme.chatTypographyFor
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class TypographyPreferencesTest {
    @get:Rule
    val composeRule = createComposeRule()

    @Test
    fun storedPreferenceParsingDefaultsCleanly() {
        assertEquals(ChatFontPreference.SERIF, ChatFontPreference.fromStored(null))
        assertEquals(ChatFontPreference.SERIF, ChatFontPreference.fromStored("unknown"))
        assertEquals(ChatFontPreference.SANS, ChatFontPreference.fromStored("sans"))
        assertEquals(ChatFontPreference.MONO, ChatFontPreference.fromStored(" MONO "))

        assertEquals(ChatTextSizePreference.MEDIUM, ChatTextSizePreference.fromStored(null))
        assertEquals(ChatTextSizePreference.MEDIUM, ChatTextSizePreference.fromStored("huge"))
        assertEquals(ChatTextSizePreference.SMALL, ChatTextSizePreference.fromStored("small"))
        assertEquals(ChatTextSizePreference.LARGE, ChatTextSizePreference.fromStored("LARGE"))
    }

    @Test
    fun chatTypographyTokensMapVendoredFontFamiliesAndSizes() {
        val sansMed = chatTypographyFor(ChatFontPreference.SANS, ChatTextSizePreference.MEDIUM)
        val serifLarge = chatTypographyFor(ChatFontPreference.SERIF, ChatTextSizePreference.LARGE)
        val monoSmall = chatTypographyFor(ChatFontPreference.MONO, ChatTextSizePreference.SMALL)

        assertEquals(RedstartSansFontFamily, sansMed.bodyStyle.fontFamily)
        assertEquals(RedstartSansFontFamily, sansMed.userBodyStyle.fontFamily)
        assertEquals(15f.sp, sansMed.bodyStyle.fontSize)
        assertEquals(15f.sp, sansMed.userBodyStyle.fontSize)
        assertEquals(RedstartMonoFontFamily, sansMed.codeFontFamily)
        assertEquals("calt, liga", sansMed.codeStyle.fontFeatureSettings)

        assertEquals(RedstartSerifFontFamily, serifLarge.bodyStyle.fontFamily)
        assertEquals(RedstartSansFontFamily, serifLarge.userBodyStyle.fontFamily)
        assertEquals(17f.sp, serifLarge.bodyStyle.fontSize)
        assertEquals(17f.sp, serifLarge.userBodyStyle.fontSize)
        assertTrue(serifLarge.bodyStyle.lineHeight.value > serifLarge.bodyStyle.fontSize.value * 1.55f)

        assertEquals(RedstartMonoFontFamily, monoSmall.bodyStyle.fontFamily)
        assertEquals(RedstartMonoFontFamily, monoSmall.userBodyStyle.fontFamily)
        assertEquals(13.5f.sp, monoSmall.bodyStyle.fontSize)
        assertEquals("calt", monoSmall.bodyStyle.fontFeatureSettings)
    }

    @Test
    fun prefsStoreHydratesChatFontAndTextSize() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences("typography_prefs_test", Context.MODE_PRIVATE)
        prefs.edit()
            .clear()
            .putString("chat_font_preference", "SERIF")
            .putString("chat_text_size_preference", "LARGE")
            .commit()

        val state = RedstartPrefsStore.loadInitialUiState(prefs) {}
        assertEquals(ChatFontPreference.SERIF, state.chatFontPreference)
        assertEquals(ChatTextSizePreference.LARGE, state.chatTextSizePreference)
    }

    @Test
    fun appearanceSectionSwitchesChatFontAndTextSizeLive() {
        var font by mutableStateOf(ChatFontPreference.SERIF)
        var size by mutableStateOf(ChatTextSizePreference.MEDIUM)
        var observedFont: ChatFontPreference? = null
        var observedSize: ChatTextSizePreference? = null

        composeRule.setContent {
            RedstartTheme(
                chatFontPreference = font,
                chatTextSizePreference = size,
            ) {
                val active = LocalChatTypography.current
                observedFont = active.fontPreference
                observedSize = active.sizePreference
                Column {
                    AppearanceAndAboutSection(
                        appearance = AppearancePreferencesUi(
                            chatFont = font,
                            chatTextSize = size,
                            onChatFontChange = { font = it },
                            onChatTextSizeChange = { size = it },
                        ),
                        onOpenAbout = {},
                    )
                    Text("Sample", style = active.bodyStyle)
                }
            }
        }

        composeRule.onNodeWithText("Chat Font").assertIsDisplayed()
        composeRule.onNodeWithText("Chat Text Size").assertIsDisplayed()
        composeRule.onNodeWithText("Sans").performClick()
        composeRule.onNodeWithText("Large").performClick()
        composeRule.waitForIdle()

        assertEquals(ChatFontPreference.SANS, observedFont)
        assertEquals(ChatTextSizePreference.LARGE, observedSize)
    }
}
