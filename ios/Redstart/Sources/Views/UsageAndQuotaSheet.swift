import RedstartCore
import SwiftUI

struct UsageAndQuotaSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var snapshot: CoreAgentQuotaSnapshot?
    @State private var knownHostCount: UInt32 = 1
    @State private var showAllAgents = false
    @State private var showAllHosts = false
    @State private var loadFence = SheetLoadFence()
    @State private var loadFailed = false
    @State private var refreshNonce = 0
    @State private var forceNextRefresh = false
    @State private var isDismissed = false

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var hasMultipleAgents: Bool {
        store.unifiedAgents.count > 1
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    sessionUsageCard
                    Divider().overlay(palette.hairline)
                    TurnTelemetrySectionView(store: store)
                    Divider().overlay(palette.hairline)
                    quotaSection
                }
                .padding(16)
            }
            .background(palette.canvas)
            .navigationTitle("Context & Account Quota")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .onAppear {
            isDismissed = false
        }
        .onDisappear {
            isDismissed = true
            loadFence.invalidatePending()
        }
        .task(id: "\(store.activeHost?.id ?? ""):\(store.connectionEpoch):\(showAllAgents):\(showAllHosts):\(refreshNonce)") {
            await fetchQuota()
        }
    }

    private var sessionUsageCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("SESSION CONTEXT")
                .font(.caption2.weight(.semibold))
                .foregroundStyle(palette.secondaryText)

            if let pct = store.usageState.contextPercent,
               let used = store.usageState.usedTokens,
               let max = store.usageState.maxTokens {
                let tint = pct >= 90 ? palette.errText : (pct >= 75 ? palette.warnText : palette.primary)
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text("\(pct)% used")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(tint)
                        Spacer()
                        Text("\(used.formatted()) / \(max.formatted()) tokens")
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.secondaryText)
                    }
                    ProgressView(value: Double(pct), total: 100.0)
                        .tint(tint)
                }
                .padding(12)
                .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .stroke(palette.hairline, lineWidth: 1)
                )

                if let cost = store.usageState.costAmount, cost > 0 {
                    let currency = store.usageState.costCurrency ?? "USD"
                    HStack {
                        Text("Session Cost")
                            .font(.caption)
                            .foregroundStyle(palette.secondaryText)
                        Spacer()
                        Text(String(format: "%.4f %@", cost, currency))
                            .font(.caption.monospaced().weight(.semibold))
                            .foregroundStyle(palette.primaryText)
                    }
                    .padding(.horizontal, 4)
                }
            } else {
                Text("No session token telemetry reported yet.")
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
            }
        }
    }

    private var quotaSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("ACCOUNT QUOTA")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(palette.secondaryText)
                Spacer()
                if showAllHosts || knownHostCount > 1 {
                    toggleChip(
                        title: showAllHosts ? "This host" : "All hosts",
                        active: showAllHosts
                    ) {
                        forceNextRefresh = false
                        showAllHosts.toggle()
                    }
                }
                if hasMultipleAgents && store.activeAgentId != nil {
                    toggleChip(
                        title: showAllAgents ? "Current" : "All agents",
                        active: showAllAgents
                    ) {
                        forceNextRefresh = false
                        showAllAgents.toggle()
                    }
                }
                Button {
                    guard !loadFence.isLoading else { return }
                    forceNextRefresh = true
                    refreshNonce += 1
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.caption.weight(.semibold))
                }
                .disabled(loadFence.isLoading)
                .accessibilityLabel("Refresh account quota")
            }

            if loadFence.isLoading {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Checking account quota…")
                        .font(.caption)
                        .foregroundStyle(palette.secondaryText)
                }
                .padding(.vertical, 12)
            } else if loadFailed && snapshot == nil {
                Text("Unable to load account quota from server.")
                    .font(.caption)
                    .foregroundStyle(palette.cautionText)
            } else if let agents = snapshot?.agents, !agents.isEmpty {
                let showHeader = agents.count > 1
                ForEach(Array(agents.enumerated()), id: \.offset) { _, entry in
                    QuotaEntryCard(
                        entry: entry,
                        showAgentHeader: showHeader,
                        palette: palette
                    )
                }
            } else {
                Text("No matching agent configured.")
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
            }
        }
    }

    private func toggleChip(title: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.caption2.weight(.semibold))
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(active ? palette.primaryContainer : palette.tonalFill, in: Capsule())
                .foregroundStyle(active ? palette.primary : palette.secondaryText)
        }
        .buttonStyle(.plain)
        .disabled(loadFence.isLoading)
    }

    private func fetchQuota() async {
        guard let host = store.activeHost else {
            let seq = loadFence.beginLoad()
            _ = loadFence.finishIfCurrent(seq: seq)
            loadFailed = true
            return
        }
        let mySeq = loadFence.beginLoad()
        let myEpoch = store.connectionEpoch
        let myHostId = host.id
        let isManualRefresh = forceNextRefresh
        forceNextRefresh = false
        loadFailed = false

        let wsUrl = host.baseUrl
        let token = store.activeToken
        let targetAgent = showAllAgents ? nil : store.activeAgentId
        let scope = showAllHosts ? "all" : nil
        let cancelToken = CoreCancelToken()

        let fetched = await withTaskCancellationHandler {
            await Task.detached {
                coreFetchAgentQuota(
                    wsUrl: wsUrl,
                    token: token,
                    agentId: targetAgent,
                    forceRefresh: isManualRefresh,
                    scope: scope,
                    cancelToken: cancelToken
                )
            }.value
        } onCancel: {
            cancelToken.cancel()
        }

        guard !Task.isCancelled,
              !isDismissed,
              store.connectionEpoch == myEpoch,
              store.activeHost?.id == myHostId
        else {
            loadFence.abortIfCurrent(seq: mySeq)
            return
        }
        guard loadFence.finishIfCurrent(seq: mySeq) else { return }

        if let fetched {
            snapshot = fetched
            knownHostCount = max(knownHostCount, fetched.hostCount)
        } else if !isManualRefresh {
            snapshot = nil
        }
        loadFailed = (fetched == nil)
    }
}

private struct QuotaEntryCard: View {
    let entry: CoreAgentQuotaEntry
    let showAgentHeader: Bool
    let palette: RedstartPalette

    var body: some View {
        let hasHost = !(entry.hostName?.isEmpty ?? true)
        VStack(alignment: .leading, spacing: 10) {
            if showAgentHeader || hasHost || !(entry.planType?.isEmpty ?? true) {
                HStack(spacing: 6) {
                    if showAgentHeader || hasHost {
                        Text(entry.label)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.primaryText)
                    }
                    if let hostName = entry.hostName, !hostName.isEmpty {
                        Text("@\(hostName)")
                            .font(.caption2.monospaced())
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.tonalFill, in: Capsule())
                            .foregroundStyle(palette.secondaryText)
                    }
                    Spacer()
                    if let plan = entry.planType, !plan.isEmpty {
                        Text(plan)
                            .font(.caption2.monospaced().weight(.semibold))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(palette.primaryContainer, in: Capsule())
                            .foregroundStyle(palette.primary)
                    }
                }
            }

            if entry.status == "ok" && !entry.groups.isEmpty {
                ForEach(Array(entry.groups.enumerated()), id: \.offset) { _, group in
                    VStack(alignment: .leading, spacing: 6) {
                        if entry.groups.count > 1 || group.name.caseInsensitiveCompare(entry.label) != .orderedSame {
                            Text(group.name)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.primaryText)
                        }
                        ForEach(group.buckets, id: \.id) { bucket in
                            QuotaBucketRowView(bucket: bucket, palette: palette)
                        }
                    }
                }
            } else if let err = entry.error, !err.isEmpty {
                Text(err)
                    .font(.caption)
                    .foregroundStyle(palette.cautionText)
            } else if let desc = entry.description, !desc.isEmpty {
                Text(desc)
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
    }
}

private struct QuotaBucketRowView: View {
    let bucket: CoreAgentQuotaBucket
    let palette: RedstartPalette

    var body: some View {
        let leftPct = QuotaFormatters.remainingPercent(bucket: bucket)
        let tint: Color = switch leftPct {
        case .none: palette.primary
        case let p? where p <= 5: palette.errText
        case let p? where p <= 15: palette.cautionText
        case let p? where p <= 30: palette.warnText
        default: palette.okText
        }
        let reset = bucket.resetTime.flatMap { QuotaFormatters.formatResetCountdown($0) }
        let rightParts = [
            leftPct.map { "\($0)% left" },
            reset.map { "resets \($0)" },
        ].compactMap { $0 }.joined(separator: " · ")

        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(bucket.label)
                    .font(.caption2)
                    .foregroundStyle(palette.secondaryText)
                Spacer()
                if !rightParts.isEmpty {
                    Text(rightParts)
                        .font(.caption2.monospaced())
                        .foregroundStyle(tint)
                }
            }
            if let leftPct {
                ProgressView(value: Double(leftPct), total: 100.0)
                    .tint(tint)
            }
        }
    }
}
