import RedstartCore
import SwiftUI
import UIKit

struct ChatTimelineView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openURL) private var openURL
    @Bindable var store: RedstartAppStore

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        VStack(spacing: 0) {
            errorNoticeView
            phoneActionBannerView

            if !store.planSteps.isEmpty {
                PlanProgressBar(steps: store.planSteps, palette: palette)
            }

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 14) {
                        if store.isLoadingSession && store.timeline.isEmpty {
                            HStack(spacing: 10) {
                                ProgressView()
                                Text("Loading session…")
                                    .font(.subheadline)
                                    .foregroundStyle(palette.secondaryText)
                            }
                            .frame(maxWidth: .infinity, alignment: .center)
                            .padding(.top, 48)
                        } else if store.timeline.isEmpty {
                            emptySessionPlaceholder
                        } else {
                            let entries = ToolRunGrouper.group(
                                items: store.timeline,
                                isGenerating: store.isGenerating
                            )
                            ForEach(entries) { entry in
                                timelineEntryRow(entry)
                                    .id(entry.id)
                            }
                        }

                        ForEach(store.pendingPermissions) { perm in
                            PermissionApprovalCard(permission: perm, palette: palette) { optionId, answers in
                                store.respondToPermission(perm, optionId: optionId, answers: answers)
                            }
                        }

                        ForEach(store.pendingElicitations) { elic in
                            ElicitationPromptCard(elicitation: elic, palette: palette) { action, contentJson in
                                store.respondToElicitation(elic, action: action, contentJson: contentJson)
                            }
                        }

                        if store.isGenerating {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.small)
                                Text("Working…")
                                    .font(.caption)
                                    .foregroundStyle(palette.secondaryText)
                            }
                            .padding(.vertical, 4)
                        }

                        Color.clear
                            .frame(height: 1)
                            .id("timeline-bottom")
                    }
                    .frame(maxWidth: 820)
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 14)
                }
                .background(palette.canvas)
                .environment(\.openURL, OpenURLAction { url in
                    if let filePath = MarkdownLinkSanitizer.resolveWorkspaceFilePath(
                        url: url,
                        cwd: store.activeCwd
                    ) {
                        store.pendingWorkspacePreview = PendingWorkspacePreview(
                            target: .file(path: filePath),
                            cwd: store.activeCwd
                        )
                        return .handled
                    }
                    if isSafeWebLinkUrl(url: url.absoluteString) {
                        return .systemAction
                    }
                    return .discarded
                })
                .onChange(of: store.timeline.count) { _, _ in
                    withAnimation(.easeOut(duration: 0.18)) {
                        proxy.scrollTo("timeline-bottom", anchor: .bottom)
                    }
                }
                .onChange(of: store.timeline.last?.text.count) { _, _ in
                    proxy.scrollTo("timeline-bottom", anchor: .bottom)
                }
            }
            .overlay(alignment: .top) {
                reconnectBannerView
                    .padding(.top, 8)
                    .padding(.horizontal, 12)
            }
            .animation(.easeInOut(duration: 0.2), value: store.reconnectBanner)

            ComposerDockView(store: store)
        }
        .task(id: "\(store.connectionEpoch):\(store.isConnected):\(store.activeSessionId ?? ""):\(store.activeCwd):\(store.isLoadingSession):\(store.isGenerating)") {
            if store.isConnected && !store.isGenerating && !store.isLoadingSession {
                await store.refreshTurnChangesSummary()
            }
        }
        .background(palette.canvas)
        .navigationTitle(store.activeSessionTitle.isEmpty ? (store.activeHost?.name ?? "Redstart") : store.activeSessionTitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if !store.isConnected, store.activeHost != nil, store.reconnectBanner == .hidden {
                    Circle()
                        .fill(palette.warnText)
                        .frame(width: 7, height: 7)
                        .accessibilityLabel("Reconnecting")
                }
                Button {
                    store.openAttentionInbox()
                } label: {
                    ZStack(alignment: .topTrailing) {
                        Image(systemName: store.fleetBadges.totalAttentionBadge > 0 ? "bell.badge.fill" : "bell")
                            .foregroundStyle(
                                store.fleetBadges.blockingAttentionCount > 0
                                    ? palette.cautionText
                                    : palette.primaryText
                            )
                        if store.fleetBadges.totalAttentionBadge > 0 {
                            Text("\(min(store.fleetBadges.totalAttentionBadge, 99))")
                                .font(.system(size: 9, weight: .bold).monospacedDigit())
                                .foregroundStyle(.white)
                                .padding(.horizontal, 4)
                                .padding(.vertical, 1)
                                .background(
                                    store.fleetBadges.blockingAttentionCount > 0 ? palette.errText : palette.primary,
                                    in: Capsule()
                                )
                                .offset(x: 7, y: -6)
                        }
                    }
                }
                .accessibilityLabel("Needs Attention")

                Button {
                    store.activeUtilitySheet = .workspaceInspector
                } label: {
                    ZStack(alignment: .topTrailing) {
                        Image(systemName: "folder")
                        if store.turnChangesSummary != nil {
                            Circle()
                                .fill(palette.primary)
                                .frame(width: 6, height: 6)
                                .offset(x: 3, y: -2)
                        }
                    }
                }
                .accessibilityLabel("Workspace and Git Inspector")

                Button {
                    store.enterHandsFreeMode()
                } label: {
                    Image(systemName: "waveform")
                }
                .accessibilityLabel("Hands-Free Voice Cockpit")

                Button {
                    store.showNewSessionSheet = true
                } label: {
                    Image(systemName: "square.and.pencil")
                }
                .accessibilityLabel("New Session")

                Menu {
                    Button {
                        store.activeUtilitySheet = .agentHub
                    } label: {
                        let active = store.fleetBadges.agentHubActiveCount
                        Label(
                            active > 0 ? "Agent Hub (\(active) active)" : "Agent Hub",
                            systemImage: "point.3.connected.trianglepath.dotted"
                        )
                    }

                    Button {
                        store.activeUtilitySheet = .usageAndQuota
                    } label: {
                        let pctLabel = store.usageState.contextPercent.map { " (\($0)%)" } ?? ""
                        Label("Context & Telemetry\(pctLabel)", systemImage: "chart.bar.xaxis")
                    }

                    Divider()

                    Button {
                        store.activeUtilitySheet = .sessionHandoff
                    } label: {
                        Label("Hand Off Session", systemImage: "arrow.triangle.branch")
                    }
                    .disabled((store.activeSessionId?.isEmpty ?? true) || store.isGenerating)

                    Button {
                        store.activeUtilitySheet = .mcpHub
                    } label: {
                        Label("MCP Hub", systemImage: "puzzlepiece.extension")
                    }

                    Button {
                        store.activeUtilitySheet = .fleetPowerTools
                    } label: {
                        Label("Host Tools", systemImage: "paperplane.circle")
                    }

                    if !store.timeline.isEmpty {
                        Divider()
                        ShareLink(item: store.exportCurrentTranscriptMarkdown()) {
                            Label("Export Transcript (Markdown)", systemImage: "square.and.arrow.up")
                        }
                        Button {
                            UIPasteboard.general.string = store.exportCurrentTranscriptMarkdown()
                        } label: {
                            Label("Copy Transcript", systemImage: "doc.on.doc")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .accessibilityLabel("Session Actions")
            }
        }
        .sheet(item: $store.pendingWorkspacePreview, onDismiss: {
            store.promoteQueuedPairingIfReady()
        }) { preview in
            WorkspacePreviewSheet(
                store: store,
                target: preview.target,
                cwd: WorkspaceFormatters.effectiveCwd(preview.cwd ?? store.activeCwd)
            )
        }
        .alert(
            "Open External Link?",
            isPresented: Binding(
                get: { store.pendingExternalUrl != nil },
                set: { if !$0 { store.pendingExternalUrl = nil } }
            ),
            presenting: store.pendingExternalUrl
        ) { rawUrl in
            Button("Open") {
                store.pendingExternalUrl = nil
                if isSafeWebLinkUrl(url: rawUrl), let url = URL(string: rawUrl) {
                    openURL(url)
                }
            }
            Button("Cancel", role: .cancel) {
                store.pendingExternalUrl = nil
            }
        } message: { rawUrl in
            Text(rawUrl)
        }
    }

    @ViewBuilder
    private var reconnectBannerView: some View {
        switch store.reconnectBanner {
        case .hidden:
            EmptyView()
        case .reconnecting(_, let message), .disconnected(let message):
            HStack(spacing: 8) {
                if case .reconnecting = store.reconnectBanner {
                    ProgressView().controlSize(.mini)
                } else {
                    Circle()
                        .fill(palette.warnText)
                        .frame(width: 7, height: 7)
                }
                Text(message)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
                Button("Reconnect") {
                    store.reconnectNow()
                }
                .font(.caption.weight(.semibold))
                .foregroundStyle(palette.primary)
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background(.ultraThinMaterial, in: Capsule())
            .overlay(Capsule().strokeBorder(palette.hairline, lineWidth: 1))
            .shadow(color: .black.opacity(0.14), radius: 8, y: 3)
            .transition(.opacity.combined(with: .move(edge: .top)))
        }
    }

    @ViewBuilder
    private var errorNoticeView: some View {
        if let err = store.errorNotice, !err.isEmpty {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .foregroundStyle(palette.errText)
                Text(err)
                    .font(.caption)
                    .foregroundStyle(palette.errText)
                    .lineLimit(2)
                Spacer()
                Button {
                    store.errorNotice = nil
                } label: {
                    Image(systemName: "xmark")
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background(palette.errText.opacity(0.10))
        }
    }

    @ViewBuilder
    private var phoneActionBannerView: some View {
        if let banner = store.phoneActionBanner {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(banner.title)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.primaryText)
                    if !banner.subtitle.isEmpty {
                        Text(banner.subtitle)
                            .font(.caption2)
                            .foregroundStyle(palette.secondaryText)
                            .lineLimit(2)
                    }
                }
                Spacer()
                if let actionLabel = banner.actionLabel {
                    Button(actionLabel) {
                        store.executePhoneActionBanner(banner)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                }
                Button {
                    store.phoneActionBanner = nil
                } label: {
                    Image(systemName: "xmark")
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background(palette.infoText.opacity(0.12))
        }
    }

    private var emptySessionPlaceholder: some View {
        VStack(spacing: 10) {
            Image(systemName: "sparkles")
                .font(.system(size: 32))
                .foregroundStyle(palette.primary)
            Text(store.agentName.isEmpty ? "Ready to collaborate" : "Connected to \(store.agentName)")
                .font(.headline)
                .foregroundStyle(palette.primaryText)
            Text("Send a message below or pick a session from the sidebar.")
                .font(.subheadline)
                .foregroundStyle(palette.secondaryText)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 72)
    }

    @ViewBuilder
    private func timelineEntryRow(_ entry: TimelineDisplayEntry) -> some View {
        switch entry {
        case .single(let item):
            timelineRow(item)
        case .activityGroup(_, let items, let summary, _, let status):
            ToolGroupDisclosureCard(
                summary: summary,
                items: items,
                status: status,
                textSize: store.chatTextSize,
                palette: palette
            )
        }
    }

    @ViewBuilder
    private func timelineRow(_ item: TimelineItem) -> some View {
        switch item.kind {
        case .userMessage:
            HStack {
                Spacer(minLength: 44)
                userMessageBubbleContent(item.text)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
        case .assistantMessage:
            MarkdownBlocksView(
                rawMarkdown: item.text,
                isStreaming: item.isStreaming,
                fontFamily: store.chatFontFamily,
                textSize: store.chatTextSize,
                palette: palette,
                hostBaseUrl: store.activeHost?.baseUrl,
                authToken: store.activeToken,
                diagramCacheEpoch: store.diagramCacheEpoch
            )
        case .thought:
            ThoughtDisclosureRow(text: item.text, isStreaming: item.isStreaming, palette: palette)
        case .toolCall(_, let title, let kind, let status, let detail):
            ToolCallCard(
                title: title,
                kind: kind,
                status: status,
                detail: detail,
                textSize: store.chatTextSize,
                palette: palette
            )
        case .systemNotice:
            Text(item.text)
                .font(.caption)
                .foregroundStyle(palette.secondaryText)
                .frame(maxWidth: .infinity, alignment: .center)
                .padding(.vertical, 4)
        }
    }

    @ViewBuilder
    private func userMessageBubbleContent(_ text: String) -> some View {
        if ComposerMarkdownFormatter.hasBlockMarkdownSyntax(text) {
            MarkdownBlocksView(
                rawMarkdown: text,
                isStreaming: false,
                fontFamily: store.chatFontFamily,
                textSize: store.chatTextSize,
                palette: palette,
                hostBaseUrl: store.activeHost?.baseUrl,
                authToken: store.activeToken,
                diagramCacheEpoch: store.diagramCacheEpoch
            )
        } else if ComposerMarkdownFormatter.hasMarkdownSyntax(text),
                  let attributed = ComposerMarkdownFormatter.renderInlineUserMarkdown(
                      text,
                      palette: palette,
                      textSize: store.chatTextSize
                  )
        {
            Text(attributed)
                .font(RedstartTypography.userBubbleFont(size: store.chatTextSize))
                .foregroundStyle(palette.primaryText)
                .textSelection(.enabled)
        } else {
            Text(text)
                .font(RedstartTypography.userBubbleFont(size: store.chatTextSize))
                .foregroundStyle(palette.primaryText)
                .textSelection(.enabled)
        }
    }
}
