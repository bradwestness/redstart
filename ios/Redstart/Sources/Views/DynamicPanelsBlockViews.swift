import RedstartCore
import SwiftUI
import UIKit

/// Dismissible status/action outcome banner displayed at the top of `DynamicPanelsSheet`.
struct DynamicPanelFeedbackBanner: View {
    let feedback: PanelActionFeedback
    let palette: RedstartPalette
    let onDismissBanner: () -> Void
    let onUsePrompt: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: feedback.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(feedback.ok ? palette.okText : palette.errText)
                Text(feedback.message)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(feedback.ok ? palette.okText : palette.errText)
                Spacer()
                Button(action: onDismissBanner) {
                    Image(systemName: "xmark")
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
            }
            if let prompt = feedback.suggestedPrompt {
                HStack(spacing: 8) {
                    Text(prompt)
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                        .lineLimit(2)
                    Spacer()
                    Button("Use Prompt") {
                        onUsePrompt(prompt)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                }
            }
            if let cmd = feedback.suggestedCommand {
                HStack(spacing: 8) {
                    Text(cmd)
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.primaryText)
                        .lineLimit(2)
                    Spacer()
                    Button("Copy Cmd") {
                        UIPasteboard.general.string = cmd
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                }
            }
        }
        .padding(12)
        .background(
            (feedback.ok ? palette.okText : palette.errText).opacity(0.10),
            in: RoundedRectangle(cornerRadius: 12)
        )
    }
}

/// Native SwiftUI renderer for all 8 declarative `CorePanelBlock` variants.
struct DynamicPanelBlockView: View {
    let panelId: String
    let block: CorePanelBlock
    let isBusy: Bool
    let textSize: ChatTextSize
    let palette: RedstartPalette
    var hostBaseUrl: String? = nil
    var authToken: String? = nil
    var diagramCacheEpoch: UInt64 = 0
    let onToggleChecklist: (_ checklistId: String, _ itemId: String, _ checked: Bool) -> Void
    let onInvokeAction: (_ action: CorePanelAction, _ value: String?) -> Void

    var body: some View {
        switch block {
        case .metrics(let title, let items):
            metricsBlock(title: title, items: items)
        case .keyValues(let title, let items):
            keyValuesBlock(title: title, items: items)
        case .table(let title, let columns, let rows):
            tableBlock(title: title, columns: columns, rows: rows)
        case .checklist(let id, let title, _, let items):
            checklistBlock(checklistId: id, title: title, items: items)
        case .text(let title, let body, let tone):
            textBlock(title: title, body: body, tone: tone)
        case .code(let title, let language, let content, let filePath):
            codeBlock(title: title, language: language, content: content, filePath: filePath)
        case .mermaid(let title, let diagram):
            HostDiagramCardView(
                kind: .mermaid,
                title: title ?? "Diagram",
                source: diagram,
                isStreaming: false,
                hostBaseUrl: hostBaseUrl,
                authToken: authToken,
                diagramCacheEpoch: diagramCacheEpoch,
                textSize: textSize,
                palette: palette
            )
        case .actions(let title, let items):
            actionsBlock(title: title, items: items)
        }
    }

    @ViewBuilder
    private func blockHeading(_ title: String?) -> some View {
        if let title, !title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            Text(title)
                .font(.caption.weight(.semibold))
                .foregroundStyle(palette.secondaryText)
                .textCase(.uppercase)
        }
    }

    private func metricsBlock(title: String?, items: [CorePanelMetric]) -> some View {
        let columns = [GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8)]
        return VStack(alignment: .leading, spacing: 6) {
            blockHeading(title)
            LazyVGrid(columns: columns, spacing: 8) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, metric in
                    let color = PanelStyleHelpers.toneColor(metric.tone, palette: palette)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(metric.label)
                            .font(.caption2)
                            .foregroundStyle(palette.secondaryText)
                            .lineLimit(1)
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text(metric.value)
                                .font(.headline.monospacedDigit().weight(.bold))
                                .foregroundStyle(color)
                                .lineLimit(1)
                                .minimumScaleFactor(0.75)
                            if let delta = metric.delta, !delta.isEmpty {
                                Text(delta)
                                    .font(.caption2.monospacedDigit().weight(.semibold))
                                    .foregroundStyle(color)
                            }
                        }
                        if metric.sparklinePoints.count >= 2 {
                            PanelSparklineView(points: metric.sparklinePoints, color: color)
                                .frame(height: 20)
                        }
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 9))
                }
            }
        }
    }

    private func keyValuesBlock(title: String?, items: [CorePanelKeyValue]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            blockHeading(title)
            VStack(spacing: 6) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, kv in
                    let valueColor = PanelStyleHelpers.toneColor(kv.tone, palette: palette)
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 8) {
                            Text(kv.key)
                                .font(.caption)
                                .foregroundStyle(palette.secondaryText)
                            Spacer()
                            Text(kv.value)
                                .font(.caption.monospaced().weight(.semibold))
                                .foregroundStyle(valueColor)
                                .lineLimit(2)
                                .multilineTextAlignment(.trailing)
                            if kv.copyable {
                                Button {
                                    UIPasteboard.general.string = kv.value
                                } label: {
                                    Image(systemName: "doc.on.doc")
                                        .font(.caption2)
                                        .foregroundStyle(palette.secondaryText)
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Copy \(kv.key)")
                            }
                        }
                        if let pct = kv.progressPct {
                            ProgressView(value: Double(min(pct, 100)), total: 100.0)
                                .tint(valueColor)
                        }
                    }
                    .padding(.vertical, 3)
                }
            }
        }
    }

    private func tableBlock(title: String?, columns: [String], rows: [[String]]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            blockHeading(title)
            ScrollView(.horizontal, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 0) {
                    if !columns.isEmpty {
                        HStack(spacing: 12) {
                            ForEach(Array(columns.enumerated()), id: \.offset) { _, col in
                                Text(col)
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(palette.secondaryText)
                                    .frame(minWidth: 88, alignment: .leading)
                            }
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .background(palette.tonalFill)
                    }
                    ForEach(Array(rows.enumerated()), id: \.offset) { idx, row in
                        if idx > 0 || !columns.isEmpty {
                            Divider().overlay(palette.hairline)
                        }
                        HStack(spacing: 12) {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                                Text(cell)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(palette.primaryText)
                                    .frame(minWidth: 88, alignment: .leading)
                                    .textSelection(.enabled)
                            }
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                    }
                }
                .background(palette.canvas, in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).stroke(palette.hairline, lineWidth: 1))
            }
        }
    }

    private func checklistBlock(
        checklistId: String,
        title: String?,
        items: [CorePanelChecklistItem]
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            blockHeading(title)
            ForEach(items, id: \.id) { item in
                let tint = PanelStyleHelpers.toneColor(item.tone, palette: palette)
                Button {
                    onToggleChecklist(checklistId, item.id, !item.checked)
                } label: {
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: item.checked ? "checkmark.square.fill" : "square")
                            .foregroundStyle(item.checked ? palette.okText : tint)
                            .padding(.top, 1)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(item.label)
                                .font(.subheadline)
                                .foregroundStyle(palette.primaryText)
                                .strikethrough(item.checked, color: palette.secondaryText)
                            if let detail = item.detail, !detail.isEmpty {
                                Text(detail)
                                    .font(.caption2)
                                    .foregroundStyle(palette.secondaryText)
                            }
                        }
                        Spacer()
                    }
                    .padding(.vertical, 3)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(isBusy)
            }
        }
    }

    private func textBlock(title: String?, body: String, tone: String) -> some View {
        let accent = PanelStyleHelpers.toneColor(tone, palette: palette)
        return VStack(alignment: .leading, spacing: 6) {
            blockHeading(title)
            Text(body)
                .font(.subheadline)
                .foregroundStyle(palette.primaryText)
                .textSelection(.enabled)
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(accent.opacity(tone.isEmpty ? 0.0 : 0.08), in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).stroke(palette.hairline, lineWidth: 1))
        }
    }

    private func codeBlock(
        title: String?,
        language: String?,
        content: String,
        filePath: String?
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                blockHeading(title ?? filePath ?? language)
                Spacer()
                Button {
                    UIPasteboard.general.string = content
                } label: {
                    Label("Copy", systemImage: "doc.on.doc")
                        .font(.caption2)
                }
                .buttonStyle(.plain)
                .foregroundStyle(palette.secondaryText)
            }
            ScrollView(.horizontal, showsIndicators: true) {
                Text(content)
                    .font(RedstartTypography.codeFont(size: textSize))
                    .foregroundStyle(palette.primaryText)
                    .textSelection(.enabled)
                    .padding(10)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.canvas, in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(palette.hairline, lineWidth: 1))
        }
    }

    private func actionsBlock(title: String?, items: [CorePanelAction]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            blockHeading(title)
            ForEach(items, id: \.id) { action in
                PanelActionRowView(
                    action: action,
                    isBusy: isBusy,
                    palette: palette,
                    onInvoke: onInvokeAction
                )
            }
        }
    }
}

private struct PanelSparklineView: View {
    let points: [CoreSparklinePoint]
    let color: Color

    var body: some View {
        GeometryReader { geo in
            let ys = points.map(\.y)
            let minY = ys.min() ?? 0
            let maxY = ys.max() ?? 1
            let span = max(0.0001, maxY - minY)
            Path { path in
                for (idx, pt) in points.enumerated() {
                    let x = geo.size.width * CGFloat(idx) / CGFloat(max(1, points.count - 1))
                    let normalizedY = (pt.y - minY) / span
                    let y = geo.size.height * (1.0 - CGFloat(normalizedY))
                    if idx == 0 {
                        path.move(to: CGPoint(x: x, y: y))
                    } else {
                        path.addLine(to: CGPoint(x: x, y: y))
                    }
                }
            }
            .stroke(color, style: StrokeStyle(lineWidth: 1.75, lineCap: .round, lineJoin: .round))
        }
    }
}

private struct PanelActionRowView: View {
    let action: CorePanelAction
    let isBusy: Bool
    let palette: RedstartPalette
    let onInvoke: (_ action: CorePanelAction, _ value: String?) -> Void

    @State private var inputText: String = ""
    @State private var selectedOption: String = ""
    @State private var initialized = false

    var body: some View {
        Group {
            switch action.kind.lowercased() {
            case "input":
                HStack(spacing: 8) {
                    TextField(action.placeholder ?? action.label, text: $inputText)
                        .font(.subheadline)
                        .padding(.horizontal, 9)
                        .padding(.vertical, 6)
                        .background(palette.canvas, in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).stroke(palette.hairline, lineWidth: 1))
                        .disabled(isBusy)
                    Button(action.submitLabel ?? "Send") {
                        onInvoke(action, inputText)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(isBusy || inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            case "pick":
                HStack(spacing: 8) {
                    Picker(action.label, selection: $selectedOption) {
                        ForEach(action.options, id: \.value) { opt in
                            Text(opt.label).tag(opt.value)
                        }
                    }
                    .pickerStyle(.menu)
                    .disabled(isBusy)
                    Spacer()
                    Button(action.submitLabel ?? "Apply") {
                        onInvoke(action, selectedOption)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(isBusy || selectedOption.isEmpty)
                }
            default:
                let isDestructive = action.tone.lowercased() == "err" || action.tone.lowercased() == "danger"
                Button(role: isDestructive ? .destructive : nil) {
                    onInvoke(action, action.defaultValue)
                } label: {
                    Text(action.label)
                        .font(.subheadline.weight(.semibold))
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(isBusy)
            }
        }
        .onAppear {
            guard !initialized else { return }
            initialized = true
            inputText = action.defaultValue ?? ""
            selectedOption = action.defaultValue ?? action.options.first?.value ?? ""
        }
    }
}
