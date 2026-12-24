package cc.westness.redstart

import android.content.SharedPreferences
import cc.westness.redstart.ui.theme.ChatFontPreference
import cc.westness.redstart.ui.theme.ChatTextSizePreference
import cc.westness.redstart.ui.theme.ThemePreference
import uniffi.redstart_core.McpServerConfig

/**
 * Pure SharedPreferences hydration and connection-setting parsers extracted from [RedstartViewModel].
 *
 * Device-global preferences (theme, voice, PTT, IME) stay in flat keys, while all per-host state
 * is hydrated from and persisted into [HostProfileStore] (`hosts_schema_version = 2`).
 */
internal object RedstartPrefsStore {
    fun loadInitialUiState(
        prefs: SharedPreferences,
        onMediaButtonEnabled: (Boolean) -> Unit,
    ): RedstartUiState {
        val registry = HostProfileStore.loadAndMigrate(prefs)
        val active = registry.activeHost

        val savedTheme = ThemePreference.fromStored(prefs.getString("theme_preference", null))
        val savedChatFont = ChatFontPreference.fromStored(prefs.getString("chat_font_preference", null))
        val savedChatTextSize = ChatTextSizePreference.fromStored(prefs.getString("chat_text_size_preference", null))
        val savedVoiceReplies = prefs.getBoolean("voice_replies_enabled", false)
        val savedConciseMode = prefs.getBoolean("concise_mode_enabled", false)
        val savedHandsFree = prefs.getBoolean("hands_free_loop", false)
        val savedRawAudio = prefs.getBoolean("raw_audio_prompts", false)
        val savedVolumeKeyPtt = prefs.getBoolean("volume_key_ptt_enabled", false)
        val savedMediaButton = prefs.getBoolean("media_button_enabled", false)
        val savedPttAutoSend = prefs.getBoolean("ptt_auto_send", true)
        val savedEnterToSend = prefs.getBoolean("enter_to_send", true)
        val globalBusyMode = BusySendMode.fromWire(prefs.getString("busy_send_mode", null))
        val effectiveBusyMode = active?.busySendMode?.let(BusySendMode::fromWire) ?: globalBusyMode
        val savedAutoArchiveDays = normalizeAutoArchiveDays(prefs.getString("auto_archive_days", null))
        val savedUnifiedMenuTab = UnifiedFilterTab.fromStored(prefs.getString("unified_menu_tab", null))
        onMediaButtonEnabled(savedMediaButton)
        val savedVoiceName = prefs.getString("tts_voice_name", null)
        val savedSpeechRate = prefs.getFloat("tts_speech_rate", 1.05f)
        val savedSpeechPitch = prefs.getFloat("tts_speech_pitch", 1.0f)

        val hostCwd = active?.defaultCwd ?: "."
        val recentCwds = active?.let { HostProfileStore.mergeRecentCwds(it.defaultCwd, it.recentCwds) }
            ?: emptyList()

        return RedstartUiState(
            activeHostId = active?.id.orEmpty(),
            hostName = active?.name ?: "Redstart",
            url = active?.url.orEmpty(),
            cwd = hostCwd,
            additionalDirs = active?.additionalDirs.orEmpty(),
            mcpServersRaw = active?.mcpServersRaw.orEmpty(),
            token = active?.token.orEmpty(),
            savedHosts = registry.hosts,
            recentCwds = recentCwds,
            activeAgentId = active?.lastAgentId,
            sessionId = active?.lastSessionId,
            pinnedSessionIds = active?.pinnedSessionIds.orEmpty(),
            archivedSessionIds = active?.archivedSessionIds.orEmpty(),
            themePreference = savedTheme,
            chatFontPreference = savedChatFont,
            chatTextSizePreference = savedChatTextSize,
            voiceRepliesEnabled = savedVoiceReplies,
            conciseModeEnabled = savedConciseMode,
            handsFreeEnabled = savedHandsFree,
            rawAudioPromptsEnabled = savedRawAudio,
            volumeKeyPttEnabled = savedVolumeKeyPtt,
            mediaButtonEnabled = savedMediaButton,
            pttAutoSendEnabled = savedPttAutoSend,
            enterToSendEnabled = savedEnterToSend,
            busySendMode = effectiveBusyMode,
            autoArchiveDays = savedAutoArchiveDays,
            unifiedMenuTab = savedUnifiedMenuTab,
            selectedVoiceName = savedVoiceName,
            speechRate = savedSpeechRate,
            speechPitch = savedSpeechPitch,
        )
    }

    fun parseAdditionalDirs(raw: String): List<String> =
        raw.split(",", "\n").map { it.trim() }.filter { it.isNotEmpty() }

    fun parseMcpServers(raw: String): List<McpServerConfig> {
        val custom = raw.split(",", "\n")
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .mapNotNull { entry ->
                val (name, url) = if (entry.contains("=")) {
                    val parts = entry.split("=", limit = 2)
                    parts[0].trim() to parts[1].trim()
                } else {
                    val host = entry.removePrefix("https://").removePrefix("http://").substringBefore("/")
                    host.ifBlank { "mcp" } to entry
                }
                if (url.startsWith("http://") || url.startsWith("https://")) {
                    McpServerConfig(name = name.ifBlank { "mcp" }, url = url)
                } else {
                    null
                }
            }
        val hasServerMcp = custom.any { it.name.equals("redstart-server", ignoreCase = true) }
        return if (hasServerMcp) {
            custom
        } else {
            custom + McpServerConfig(name = "redstart-server", url = "http://127.0.0.1:9123/mcp")
        }
    }
}
