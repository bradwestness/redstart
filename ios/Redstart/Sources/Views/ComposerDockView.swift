import PhotosUI
import RedstartCore
import SwiftUI
import UniformTypeIdentifiers

struct ComposerDockView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var showPhotoPicker = false
    @State private var selectedPhotoItems: [PhotosPickerItem] = []
    @State private var showFileImporter = false
    @State private var activeImportCount = 0
    @State private var holdDictationActive = false
    @State private var showMarkdownToolbar = false
    @State private var showMarkdownPreview = false

    private var isLoadingAttachments: Bool { activeImportCount > 0 }

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var canSend: Bool {
        let hasText = !store.composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return store.isConnected && (hasText || !store.pendingAttachments.isEmpty)
    }

    var body: some View {
        VStack(spacing: 0) {
            Divider().overlay(palette.hairline)

            if !store.queuedPrompts.isEmpty {
                queuedTray
            }

            if !store.pendingAttachments.isEmpty {
                ComposerAttachmentStrip(
                    attachments: store.pendingAttachments,
                    palette: palette
                ) { id in
                    store.removeComposerAttachment(id: id)
                }
            }

            ComposerVoiceStatusBanner(
                store: store,
                palette: palette,
                canSend: canSend
            ) {
                Task { await toggleAudioClipRecording() }
            }

            if !store.configOptions.isEmpty
                || !store.slashCommands.isEmpty
                || store.turnChangesSummary != nil
                || store.usageState.contextPercent != nil
            {
                controlsRail
            }

            ComposerMarkdownSection(
                showToolbar: showMarkdownToolbar,
                showPreview: showMarkdownPreview,
                rawMarkdown: store.composerText,
                fontFamily: store.chatFontFamily,
                textSize: store.chatTextSize,
                palette: palette,
                hostBaseUrl: store.activeHost?.baseUrl,
                authToken: store.activeToken,
                diagramCacheEpoch: store.diagramCacheEpoch,
                onAction: applyMarkdownAction,
                onTogglePreview: { showMarkdownPreview.toggle() }
            )

            HStack(alignment: .bottom, spacing: 8) {
                attachMenuButton

                markdownToggleButton

                TextField(
                    store.isGenerating ? "Queue or steer follow-up…" : "Message agent…",
                    text: $store.composerText,
                    axis: .vertical
                )
                .lineLimit(1...6)
                .textFieldStyle(.plain)
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 18, style: .continuous)
                        .stroke(palette.hairline, lineWidth: 1)
                )

                voiceButton

                sendOrStopControls
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
        }
        .background(palette.chromeSurface)
        .photosPicker(
            isPresented: $showPhotoPicker,
            selection: $selectedPhotoItems,
            maxSelectionCount: max(1, AttachmentEncoder.maxAttachmentsPerPrompt - store.pendingAttachments.count),
            matching: .images
        )
        .onChange(of: selectedPhotoItems) { _, newItems in
            guard !newItems.isEmpty else { return }
            let items = newItems
            selectedPhotoItems = []
            Task { await importSelectedPhotos(items) }
        }
        .fileImporter(
            isPresented: $showFileImporter,
            allowedContentTypes: [.plainText, .sourceCode, .json, .yaml, .xml, .commaSeparatedText, .data],
            allowsMultipleSelection: true
        ) { result in
            switch result {
            case .success(let urls):
                Task { await importSelectedFiles(urls) }
            case .failure(let err):
                store.errorNotice = err.localizedDescription
            }
        }
    }

    private var attachMenuButton: some View {
        Menu {
            Button {
                showPhotoPicker = true
            } label: {
                Label("Attach Photos", systemImage: "photo.on.rectangle")
            }
            Button {
                showFileImporter = true
            } label: {
                Label("Attach Text / Code File", systemImage: "doc.badge.plus")
            }
            Button {
                Task { await toggleAudioClipRecording() }
            } label: {
                Label(
                    store.audioClipRecorder.isRecording ? "Stop Audio Recording" : "Record Audio Clip",
                    systemImage: store.audioClipRecorder.isRecording ? "stop.circle" : "waveform.badge.mic"
                )
            }
            Divider()
            Button {
                showMarkdownToolbar.toggle()
                if !showMarkdownToolbar { showMarkdownPreview = false }
            } label: {
                Label(
                    showMarkdownToolbar ? "Hide Markdown Toolbar" : "Markdown Formatting",
                    systemImage: "textformat"
                )
            }
            Button {
                store.enterHandsFreeMode()
            } label: {
                Label("Hands-Free Voice Cockpit", systemImage: "waveform.circle")
            }
        } label: {
            Group {
                if isLoadingAttachments {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: "plus.circle")
                        .font(.system(size: 24))
                        .foregroundStyle(palette.secondaryText)
                }
            }
            .frame(width: 30, height: 34)
        }
        .disabled(isLoadingAttachments || store.pendingAttachments.count >= AttachmentEncoder.maxAttachmentsPerPrompt)
        .accessibilityLabel("Attach photos or files")
    }

    private var markdownToggleButton: some View {
        Button {
            showMarkdownToolbar.toggle()
            if !showMarkdownToolbar { showMarkdownPreview = false }
        } label: {
            Image(systemName: "textformat")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(showMarkdownToolbar ? palette.primary : palette.secondaryText)
                .frame(width: 26, height: 34)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(showMarkdownToolbar ? "Hide Markdown toolbar" : "Markdown formatting")
    }

    private func applyMarkdownAction(_ action: ComposerMarkdownAction) {
        let result = ComposerMarkdownFormatter.apply(action, to: store.composerText)
        store.composerText = result.text
    }

    private var voiceButton: some View {
        let isRecordingClip = store.audioClipRecorder.isRecording
        let isListening = store.voiceController.state.isListening || isRecordingClip
        let isLocked = store.voiceController.state.isLockedHandsFree

        return Image(systemName: isRecordingClip ? "stop.circle.fill" : (isListening ? (isLocked ? "mic.fill" : "waveform.circle.fill") : "mic"))
            .font(.system(size: 22))
            .foregroundStyle(isListening ? palette.errText : palette.secondaryText)
            .frame(width: 30, height: 34)
            .contentShape(Rectangle())
            .onTapGesture {
                if store.pttRawAudio || isRecordingClip {
                    Task { await toggleAudioClipRecording() }
                } else if store.voiceController.state.isListening {
                    store.voiceController.finishDictation()
                } else {
                    store.voiceController.startDictation(
                        currentDraft: store.composerText,
                        lockedHandsFree: true
                    ) { updated in
                        store.composerText = updated
                    }
                }
            }
            .gesture(
                LongPressGesture(minimumDuration: 0.25)
                    .sequenced(before: DragGesture(minimumDistance: 0))
                    .onChanged { value in
                        switch value {
                        case .second(true, let drag):
                            if !holdDictationActive {
                                holdDictationActive = true
                                store.voiceController.startDictation(
                                    currentDraft: store.composerText,
                                    lockedHandsFree: false
                                ) { updated in
                                    store.composerText = updated
                                }
                            }
                            if let drag, drag.translation.width < -50 {
                                store.voiceController.lockHandsFree()
                            }
                        default:
                            break
                        }
                    }
                    .onEnded { _ in
                        if holdDictationActive {
                            holdDictationActive = false
                            if !store.voiceController.state.isLockedHandsFree {
                                store.voiceController.finishDictation()
                                if store.pttAutoSend && canSend {
                                    store.sendPrompt()
                                }
                            }
                        }
                    }
            )
            .accessibilityLabel(isListening ? "Stop voice dictation" : "Voice dictation (tap or hold)")
    }

    @ViewBuilder
    private var sendOrStopControls: some View {
        if store.isGenerating {
            if canSend {
                Menu {
                    Button {
                        store.sendPrompt(queueMode: "steer")
                    } label: {
                        Label("Interrupt / Steer Now", systemImage: "bolt.fill")
                    }
                    Button {
                        store.sendPrompt(queueMode: "queue")
                    } label: {
                        Label("Queue After Turn", systemImage: "text.append")
                    }
                } label: {
                    Image(systemName: "arrow.up.circle.fill")
                        .font(.system(size: 30))
                        .foregroundStyle(palette.primary)
                } primaryAction: {
                    store.sendPrompt(queueMode: store.busySendMode.wireQueueMode)
                }
                .accessibilityLabel(
                    store.busySendMode == .interrupt
                        ? "Interrupt active turn (hold for options)"
                        : "Queue message after turn (hold for options)"
                )
            }

            Button {
                store.cancelActiveTurn()
            } label: {
                Image(systemName: "stop.circle.fill")
                    .font(.system(size: 30))
                    .foregroundStyle(palette.errText)
            }
            .accessibilityLabel("Stop generating")
        } else {
            Button {
                store.sendPrompt()
            } label: {
                Image(systemName: "arrow.up.circle.fill")
                    .font(.system(size: 30))
                    .foregroundStyle(canSend ? palette.primary : palette.secondaryText.opacity(0.45))
            }
            .disabled(!canSend)
            .accessibilityLabel("Send message")
        }
    }

    private var queuedTray: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(store.queuedPrompts, id: \.id) { item in
                    HStack(spacing: 6) {
                        Image(systemName: "clock")
                            .font(.caption2)
                            .foregroundStyle(palette.warnText)
                        Text(item.displayLabel)
                            .font(.caption)
                            .lineLimit(1)
                        Button {
                            store.deleteQueuedPrompt(id: item.id)
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.caption)
                                .foregroundStyle(palette.secondaryText)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 9)
                    .padding(.vertical, 5)
                    .background(palette.tonalFill, in: Capsule())
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }

    private var controlsRail: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                if let changes = store.turnChangesSummary {
                    TurnChangesPillButton(summary: changes, palette: palette) {
                        store.activeUtilitySheet = .workspaceInspector
                    }
                }

                if let pct = store.usageState.contextPercent {
                    Button {
                        store.activeUtilitySheet = .usageAndQuota
                    } label: {
                        HStack(spacing: 3) {
                            Image(systemName: "gauge.with.needle")
                                .font(.system(size: 10))
                            Text("\(pct)%")
                                .font(.caption2.monospacedDigit().weight(.semibold))
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 5)
                        .background(palette.tonalFill, in: Capsule())
                        .foregroundStyle(pct >= 90 ? palette.errText : palette.secondaryText)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Context usage \(pct) percent")
                }

                if !store.slashCommands.isEmpty {
                    Menu {
                        ForEach(store.slashCommands, id: \.name) { cmd in
                            let displayName = TimelineMutationReducer.normalizedSlashCommandName(cmd.name) ?? cmd.name
                            let label = cmd.description.isEmpty ? displayName : "\(displayName) — \(cmd.description)"
                            Button(label) {
                                store.composerText = "\(displayName) "
                            }
                        }
                    } label: {
                        Label("Commands", systemImage: "command")
                            .font(.caption2.weight(.medium))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 5)
                            .background(palette.tonalFill, in: Capsule())
                            .foregroundStyle(palette.secondaryText)
                    }
                }

                ForEach(store.configOptions, id: \.id) { opt in
                    let activeLabel = opt.options.first(where: { $0.value == opt.currentValue })?.name
                        ?? opt.currentValue
                    Menu {
                        ForEach(opt.options, id: \.value) { choice in
                            Button {
                                store.setConfigOption(configId: opt.id, value: choice.value)
                            } label: {
                                if choice.value == opt.currentValue {
                                    Label(choice.name, systemImage: "checkmark")
                                } else {
                                    Text(choice.name)
                                }
                            }
                        }
                    } label: {
                        HStack(spacing: 4) {
                            Text(activeLabel)
                                .lineLimit(1)
                            Image(systemName: "chevron.up.chevron.down")
                                .font(.system(size: 9))
                        }
                        .font(.caption2.weight(.medium))
                        .padding(.horizontal, 9)
                        .padding(.vertical, 5)
                        .background(palette.tonalFill, in: Capsule())
                        .foregroundStyle(palette.primaryText)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }

    private func importSelectedPhotos(_ items: [PhotosPickerItem]) async {
        activeImportCount += 1
        defer { activeImportCount -= 1 }
        let fence = store.currentComposerAttachmentFence
        for (idx, item) in items.enumerated() {
            guard store.currentComposerAttachmentFence == fence else { break }
            guard store.pendingAttachments.count < AttachmentEncoder.maxAttachmentsPerPrompt else {
                store.errorNotice = AttachmentEncodeError.limitReached(AttachmentEncoder.maxAttachmentsPerPrompt).message
                break
            }
            guard let data = try? await item.loadTransferable(type: Data.self) else {
                if store.currentComposerAttachmentFence == fence {
                    store.errorNotice = AttachmentEncodeError.unsupportedImage.message
                }
                continue
            }
            guard store.currentComposerAttachmentFence == fence else { break }
            let displayName = "Photo \(idx + 1).jpg"
            let outcome = await Task.detached {
                AttachmentEncoder.encodeBoundedImageData(data, displayName: displayName)
            }.value
            guard store.currentComposerAttachmentFence == fence else { break }
            switch outcome {
            case .success(let attachment):
                _ = store.addComposerAttachment(attachment)
            case .failure(let err):
                store.errorNotice = err.message
            }
        }
    }

    private func importSelectedFiles(_ urls: [URL]) async {
        activeImportCount += 1
        defer { activeImportCount -= 1 }
        let fence = store.currentComposerAttachmentFence
        for url in urls {
            guard store.currentComposerAttachmentFence == fence else { break }
            guard store.pendingAttachments.count < AttachmentEncoder.maxAttachmentsPerPrompt else {
                store.errorNotice = AttachmentEncodeError.limitReached(AttachmentEncoder.maxAttachmentsPerPrompt).message
                break
            }
            let outcome = await Task.detached {
                AttachmentEncoder.loadBoundedAttachment(from: url)
            }.value
            guard store.currentComposerAttachmentFence == fence else { break }
            switch outcome {
            case .success(let attachment):
                _ = store.addComposerAttachment(attachment)
            case .failure(let err):
                store.errorNotice = err.message
            }
        }
    }

    private func toggleAudioClipRecording() async {
        if store.audioClipRecorder.isRecording {
            guard let outcome = store.audioClipRecorder.finishRecording() else { return }
            switch outcome {
            case .success(let attachment):
                _ = store.addComposerAttachment(attachment)
                if store.pttAutoSend && canSend { store.sendPrompt() }
            case .failure(let err):
                store.errorNotice = err.message
            }
        } else {
            let started = await store.audioClipRecorder.startRecording()
            if !started, let err = store.audioClipRecorder.errorMessage {
                store.errorNotice = err
            }
        }
    }
}
