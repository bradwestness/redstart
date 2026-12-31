import Foundation
import RedstartCore

extension RedstartAppStore {
    private enum PrefDefaultsKey {
        static let busySendMode = "redstart.ios.busy_send_mode"
        static let autoArchiveDays = "redstart.ios.auto_archive_days"
        static let conciseMode = "redstart.ios.concise_mode"
        static let pttAutoSend = "redstart.ios.ptt_auto_send"
        static let pttRawAudio = "redstart.ios.ptt_raw_audio"
        static let spokenReplies = "redstart.ios.spoken_replies"
        static let ttsVoice = "redstart.ios.tts_voice"
        static let ttsRate = "redstart.ios.tts_rate"
    }

    func loadPersistedSyncedPreferences() {
        let defaults = UserDefaults.standard
        isApplyingRemotePrefs = true
        defer { isApplyingRemotePrefs = false }

        if let rawBusy = defaults.string(forKey: PrefDefaultsKey.busySendMode),
           let parsed = BusySendMode(rawValue: rawBusy)
        {
            busySendMode = parsed
        }
        if defaults.object(forKey: PrefDefaultsKey.autoArchiveDays) != nil,
           let parsed = AutoArchiveDays(rawValue: defaults.integer(forKey: PrefDefaultsKey.autoArchiveDays))
        {
            autoArchiveDays = parsed
        }
        if defaults.object(forKey: PrefDefaultsKey.conciseMode) != nil {
            conciseMode = defaults.bool(forKey: PrefDefaultsKey.conciseMode)
        }
        if defaults.object(forKey: PrefDefaultsKey.pttAutoSend) != nil {
            pttAutoSend = defaults.bool(forKey: PrefDefaultsKey.pttAutoSend)
        }
        if defaults.object(forKey: PrefDefaultsKey.pttRawAudio) != nil {
            pttRawAudio = defaults.bool(forKey: PrefDefaultsKey.pttRawAudio)
        }
        if defaults.object(forKey: PrefDefaultsKey.spokenReplies) != nil {
            spokenRepliesEnabled = defaults.bool(forKey: PrefDefaultsKey.spokenReplies)
        }
        if let rawVoice = defaults.string(forKey: PrefDefaultsKey.ttsVoice) {
            ttsVoiceIdentifier = rawVoice
        }
        if defaults.object(forKey: PrefDefaultsKey.ttsRate) != nil {
            ttsSpeechRate = SyncedPrefsCodec.clampSpeechRateMultiplier(
                defaults.double(forKey: PrefDefaultsKey.ttsRate)
            )
        }
        syncVoiceControllerSettings()
    }

    func syncVoiceControllerSettings() {
        voiceController.preferredVoiceIdentifier = ttsVoiceIdentifier
        voiceController.speechRateMultiplier = ttsSpeechRate
    }

    func persistLocalSyncedPrefs() {
        let defaults = UserDefaults.standard
        defaults.set(busySendMode.rawValue, forKey: PrefDefaultsKey.busySendMode)
        defaults.set(autoArchiveDays.rawValue, forKey: PrefDefaultsKey.autoArchiveDays)
        defaults.set(conciseMode, forKey: PrefDefaultsKey.conciseMode)
        defaults.set(pttAutoSend, forKey: PrefDefaultsKey.pttAutoSend)
        defaults.set(pttRawAudio, forKey: PrefDefaultsKey.pttRawAudio)
        defaults.set(spokenRepliesEnabled, forKey: PrefDefaultsKey.spokenReplies)
        defaults.set(ttsVoiceIdentifier, forKey: PrefDefaultsKey.ttsVoice)
        defaults.set(ttsSpeechRate, forKey: PrefDefaultsKey.ttsRate)
    }

    func currentSyncedPrefsSnapshot() -> SyncedPrefsSnapshot {
        SyncedPrefsSnapshot(
            theme: themePreference,
            busySendMode: busySendMode,
            autoArchiveDays: autoArchiveDays,
            conciseMode: conciseMode,
            pttAutoSend: pttAutoSend,
            pttRawAudio: pttRawAudio,
            spokenRepliesEnabled: spokenRepliesEnabled,
            ttsVoiceIdentifier: ttsVoiceIdentifier,
            ttsSpeechRate: ttsSpeechRate
        )
    }

    func applySyncedPrefsSnapshot(_ snapshot: SyncedPrefsSnapshot) {
        isApplyingRemotePrefs = true
        defer { isApplyingRemotePrefs = false }

        themePreference = snapshot.theme
        busySendMode = snapshot.busySendMode
        autoArchiveDays = snapshot.autoArchiveDays
        conciseMode = snapshot.conciseMode
        pttAutoSend = snapshot.pttAutoSend
        pttRawAudio = snapshot.pttRawAudio
        spokenRepliesEnabled = snapshot.spokenRepliesEnabled
        ttsVoiceIdentifier = snapshot.ttsVoiceIdentifier
        ttsSpeechRate = snapshot.ttsSpeechRate
        persistLocalSyncedPrefs()
        syncVoiceControllerSettings()
    }

    func handleSyncedPrefChanged(key: String, value: String) {
        persistLocalSyncedPrefs()
        pushSyncedPrefIfNeeded(key: key, value: value)
    }

    func pushSyncedPrefIfNeeded(key: String, value: String) {
        guard !isApplyingRemotePrefs, let host = activeHost else { return }
        let wsUrl = host.baseUrl
        let token = activeToken
        Task {
            _ = await SyncedPreferencesClient.shared.updatePrefs(
                wsUrl: wsUrl,
                token: token,
                prefs: [key: value]
            )
        }
    }

    func refreshSyncedPreferencesFromHost() async {
        guard let host = activeHost else { return }
        let myEpoch = connectionEpoch
        let wsUrl = host.baseUrl
        let token = activeToken
        let res = await SyncedPreferencesClient.shared.fetchPrefs(wsUrl: wsUrl, token: token)
        guard connectionEpoch == myEpoch else { return }
        if case .success(let payload) = res {
            var next = currentSyncedPrefsSnapshot()
            SyncedPrefsCodec.applyRemotePrefs(payload.prefs, to: &next)
            applySyncedPrefsSnapshot(next)
            if let multi = payload.hasMultipleHosts, multi {
                hasMultipleHosts = true
            }
        }
    }

    func syncSettingsAcrossHosts() async -> (ok: Bool, message: String) {
        guard let host = activeHost else {
            return (false, "Connect to a host first.")
        }
        let wsUrl = host.baseUrl
        let token = activeToken
        let res = await SyncedPreferencesClient.shared.syncFleetSettings(wsUrl: wsUrl, token: token)
        switch res {
        case .success(let summary):
            await refreshSyncedPreferencesFromHost()
            return (true, SyncedPrefsCodec.formatSyncSummary(summary))
        case .failure(let err):
            return (false, err.localizedDescription)
        }
    }

    func conciseSystemPromptIfEnabled() -> String? {
        conciseMode ? SyncedPrefsCodec.conciseModeSystemPrompt : nil
    }

    func refreshTurnChangesSummary() async {
        guard let host = activeHost else {
            turnChangesSummary = nil
            return
        }
        let myEpoch = connectionEpoch
        let wsUrl = host.baseUrl
        let token = activeToken
        let cwd = WorkspaceFormatters.effectiveCwd(activeCwd)
        let status = await Task.detached {
            coreFetchGitStatus(wsUrl: wsUrl, token: token, cwd: cwd)
        }.value
        guard connectionEpoch == myEpoch else { return }
        if let status, status.isRepo {
            turnChangesSummary = TurnChangesSummary.from(files: status.files)
        } else {
            turnChangesSummary = nil
        }
    }

    func exportCurrentTranscriptMarkdown() -> String {
        TranscriptMarkdownExporter.renderMarkdown(
            title: activeSessionTitle,
            hostName: activeHost?.name,
            agentName: agentName,
            cwd: activeCwd,
            items: timeline
        )
    }
}
