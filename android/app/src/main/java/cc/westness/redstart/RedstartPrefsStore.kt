package cc.westness.redstart

import android.content.SharedPreferences
import cc.westness.redstart.ui.theme.ThemePreference
import uniffi.redstart_core.McpServerConfig

/**
 * Pure SharedPreferences hydration and connection-setting parsers extracted from [RedstartViewModel].
 */
internal object RedstartPrefsStore {
    fun loadInitialUiState(
        prefs: SharedPreferences,
        onMediaButtonEnabled: (Boolean) -> Unit,
    ): RedstartUiState {
        val savedUrl = prefs.getString("url", "") ?: ""
        val savedName = prefs.getString("host_name", "Redstart") ?: "Redstart"
        val savedCwd = prefs.getString("cwd", ".") ?: "."
        val savedAdditionalDirs = prefs.getString("additional_dirs", "") ?: ""
        val savedMcpServers = prefs.getString("mcp_servers", "") ?: ""
        val savedToken = TokenCipher.readAndMigrate(prefs, "token")
        val savedSession = prefs.getString("session_id", null)
        val savedTheme = ThemePreference.fromStored(prefs.getString("theme_preference", null))
        val savedVoiceReplies = prefs.getBoolean("voice_replies_enabled", false)
        val savedConciseMode = prefs.getBoolean("concise_mode_enabled", false)
        val savedHandsFree = prefs.getBoolean("hands_free_loop", false)
        val savedRawAudio = prefs.getBoolean("raw_audio_prompts", false)
        val savedVolumeKeyPtt = prefs.getBoolean("volume_key_ptt_enabled", false)
        val savedMediaButton = prefs.getBoolean("media_button_enabled", false)
        val savedPttAutoSend = prefs.getBoolean("ptt_auto_send", true)
        val savedEnterToSend = prefs.getBoolean("enter_to_send", true)
        val savedBusySendMode = BusySendMode.fromWire(prefs.getString("busy_send_mode", null))
        onMediaButtonEnabled(savedMediaButton)
        val savedVoiceName = prefs.getString("tts_voice_name", null)
        val savedSpeechRate = prefs.getFloat("tts_speech_rate", 1.05f)
        val savedSpeechPitch = prefs.getFloat("tts_speech_pitch", 1.0f)
        val savedPinned = prefs.getStringSet("pinned_session_ids", emptySet())?.toSet() ?: emptySet()
        val savedArchived = prefs.getStringSet("archived_session_ids", emptySet())?.toSet() ?: emptySet()
        val savedHosts = loadSavedHostsFromPrefs(prefs)
        val savedRecentCwds = loadRecentCwds(prefs, savedCwd)
        return RedstartUiState(
            hostName = savedName,
            url = savedUrl,
            cwd = savedCwd,
            additionalDirs = savedAdditionalDirs,
            mcpServersRaw = savedMcpServers,
            token = savedToken,
            savedHosts = savedHosts,
            recentCwds = savedRecentCwds,
            sessionId = savedSession,
            pinnedSessionIds = savedPinned,
            archivedSessionIds = savedArchived,
            themePreference = savedTheme,
            voiceRepliesEnabled = savedVoiceReplies,
            conciseModeEnabled = savedConciseMode,
            handsFreeEnabled = savedHandsFree,
            rawAudioPromptsEnabled = savedRawAudio,
            volumeKeyPttEnabled = savedVolumeKeyPtt,
            mediaButtonEnabled = savedMediaButton,
            pttAutoSendEnabled = savedPttAutoSend,
            enterToSendEnabled = savedEnterToSend,
            busySendMode = savedBusySendMode,
            selectedVoiceName = savedVoiceName,
            speechRate = savedSpeechRate,
            speechPitch = savedSpeechPitch,
        )
    }

    fun loadRecentCwds(prefs: SharedPreferences, defaultCwd: String): List<String> {
        val raw = prefs.getString("recent_cwds", null).orEmpty()
        val parsed = raw.lines().map { it.trim() }.filter { it.isNotEmpty() }
        return (listOf(defaultCwd) + parsed).distinct().take(12)
    }

    fun recordRecentCwd(prefs: SharedPreferences, existing: List<String>, cwd: String): List<String> {
        val trimmed = cwd.trim()
        if (trimmed.isEmpty()) return existing
        val updated = (listOf(trimmed) + existing).distinct().take(12)
        prefs.edit().putString("recent_cwds", updated.joinToString("\n")).apply()
        return updated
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
