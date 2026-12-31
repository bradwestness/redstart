import SwiftUI

/// Per-turn generation performance, token, phase-duration, and throughput breakdown section
/// embedded inside `UsageAndQuotaSheet`.
struct TurnTelemetrySectionView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var turns: [TurnTelemetryItem] = []
    @State private var isLoading = false
    @State private var errorMessage: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("TURN TELEMETRY")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(palette.secondaryText)
                Spacer()
                if isLoading {
                    ProgressView().controlSize(.mini)
                }
            }

            if let errorMessage, !errorMessage.isEmpty {
                Text(errorMessage)
                    .font(.caption)
                    .foregroundStyle(palette.errText)
            } else if turns.isEmpty && !isLoading {
                Text("No recorded turn telemetry for this session yet.")
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.hairline, lineWidth: 1))
            } else {
                ForEach(turns.prefix(12)) { turn in
                    turnCard(turn)
                }
            }
        }
        .task(id: "\(store.connectionEpoch):\(store.activeSessionId ?? ""):\(store.timeline.count)") {
            await loadTelemetry()
        }
    }

    @ViewBuilder
    private func turnCard(_ turn: TurnTelemetryItem) -> some View {
        let fractions = TelemetryFormatter.phaseFractions(for: turn)
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("Turn #\(turn.turnIndex)")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.primaryText)
                if let model = turn.modelId, !model.isEmpty {
                    Text(model)
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                        .lineLimit(1)
                }
                Spacer()
                Text(TelemetryFormatter.formatDurationMs(turn.durationMs))
                    .font(.caption.monospacedDigit().weight(.semibold))
                    .foregroundStyle(palette.primary)
            }

            HStack(spacing: 12) {
                if let ttft = turn.ttftMs {
                    metricChip("TTFT", TelemetryFormatter.formatDurationMs(ttft))
                }
                if let tps = TelemetryFormatter.formatTpsX10(turn.activeTpsX10) {
                    metricChip("Speed", tps)
                }
                metricChip("Out", "\(turn.outputTokens.formatted()) tok")
                if turn.toolCount > 0 {
                    metricChip("Tools", "\(turn.toolCount)")
                }
                if let cost = TelemetryFormatter.formatCost(amount: turn.costAmount, currency: turn.costCurrency) {
                    metricChip("Cost", cost)
                }
            }

            if fractions.thinking + fractions.streaming + fractions.tool > 0 {
                GeometryReader { geo in
                    HStack(spacing: 1) {
                        if fractions.thinking > 0 {
                            Rectangle()
                                .fill(palette.purpleText.opacity(0.85))
                                .frame(width: max(2, geo.size.width * fractions.thinking))
                        }
                        if fractions.streaming > 0 {
                            Rectangle()
                                .fill(palette.primary.opacity(0.9))
                                .frame(width: max(2, geo.size.width * fractions.streaming))
                        }
                        if fractions.tool > 0 {
                            Rectangle()
                                .fill(palette.infoText.opacity(0.85))
                                .frame(width: max(2, geo.size.width * fractions.tool))
                        }
                    }
                    .clipShape(Capsule())
                }
                .frame(height: 5)
            }

            if !turn.sparklineTpsX10.isEmpty {
                sparklineView(turn.sparklineTpsX10)
            }
        }
        .padding(12)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.hairline, lineWidth: 1))
    }

    private func metricChip(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(label)
                .font(.system(size: 9, weight: .medium))
                .foregroundStyle(palette.secondaryText)
            Text(value)
                .font(.caption2.monospacedDigit().weight(.semibold))
                .foregroundStyle(palette.primaryText)
        }
    }

    private func sparklineView(_ buckets: [Int64]) -> some View {
        let peak = max(1, buckets.max() ?? 1)
        return HStack(alignment: .bottom, spacing: 2) {
            ForEach(Array(buckets.enumerated()), id: \.offset) { _, val in
                let ratio = CGFloat(max(0, val)) / CGFloat(peak)
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(palette.primary.opacity(0.7))
                    .frame(maxWidth: .infinity)
                    .frame(height: max(2, 18 * ratio))
            }
        }
        .frame(height: 18)
    }

    private func loadTelemetry() async {
        guard let host = store.activeHost,
              let sid = store.activeSessionId,
              !sid.isEmpty
        else {
            turns = []
            return
        }
        isLoading = true
        errorMessage = nil
        let res = await McpHubAndTelemetryClient.shared.fetchSessionTelemetry(
            wsUrl: host.baseUrl,
            token: store.activeToken,
            sessionId: sid
        )
        isLoading = false
        switch res {
        case .success(let list):
            turns = list.sorted { $0.turnIndex > $1.turnIndex }
        case .failure(let err):
            errorMessage = err.localizedDescription
        }
    }
}
