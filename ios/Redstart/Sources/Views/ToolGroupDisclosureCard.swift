import SwiftUI

/// Compact collapsible activity pill summarizing consecutive tool calls and agent thoughts,
/// expanding to an indented left-rail stack of individual tool/thought cards.
struct ToolGroupDisclosureCard: View {
    let summary: String
    let items: [TimelineItem]
    let status: ToolGroupStatus
    let textSize: ChatTextSize
    let palette: RedstartPalette

    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button {
                withAnimation(.easeInOut(duration: 0.16)) {
                    expanded.toggle()
                }
            } label: {
                HStack(spacing: 8) {
                    statusIcon
                    Text(summary)
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(status == .active ? palette.primaryText : palette.secondaryText)
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Spacer(minLength: 4)
                    if items.count > 1 {
                        Text("\(items.count)")
                            .font(.caption2.monospacedDigit().weight(.semibold))
                            .foregroundStyle(palette.secondaryText)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.tonalFill, in: Capsule())
                    }
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(palette.secondaryText.opacity(0.75))
                }
                .padding(.horizontal, 11)
                .padding(.vertical, 8)
                .background(
                    palette.elevatedSurface,
                    in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .stroke(borderTint, lineWidth: 1)
                )
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(summary), \(expanded ? "expanded" : "collapsed")")

            if expanded {
                HStack(alignment: .top, spacing: 10) {
                    RoundedRectangle(cornerRadius: 1.5)
                        .fill(railTint)
                        .frame(width: 2)
                        .padding(.vertical, 4)

                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(items) { item in
                            expandedItemView(item)
                        }
                    }
                }
                .padding(.leading, 8)
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
    }

    @ViewBuilder
    private var statusIcon: some View {
        switch status {
        case .active:
            ProgressView()
                .controlSize(.mini)
        case .done:
            Image(systemName: "checkmark.circle.fill")
                .font(.footnote)
                .foregroundStyle(palette.okText)
        case .error:
            Image(systemName: "exclamationmark.circle.fill")
                .font(.footnote)
                .foregroundStyle(palette.errText)
        }
    }

    private var borderTint: Color {
        switch status {
        case .active: palette.primary.opacity(0.42)
        case .done: palette.hairline
        case .error: palette.errText.opacity(0.45)
        }
    }

    private var railTint: Color {
        switch status {
        case .active: palette.primary.opacity(0.55)
        case .done: palette.hairline
        case .error: palette.errText.opacity(0.55)
        }
    }

    @ViewBuilder
    private func expandedItemView(_ item: TimelineItem) -> some View {
        switch item.kind {
        case .thought:
            ThoughtDisclosureRow(text: item.text, isStreaming: item.isStreaming, palette: palette)
        case .toolCall(_, let title, let kind, let status, let detail):
            ToolCallCard(
                title: title,
                kind: kind,
                status: status,
                detail: detail,
                textSize: textSize,
                palette: palette
            )
        default:
            EmptyView()
        }
    }
}

struct ThoughtDisclosureRow: View {
    let text: String
    let isStreaming: Bool
    let palette: RedstartPalette

    @State private var expanded = false

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            Text(text)
                .font(.caption)
                .foregroundStyle(palette.secondaryText)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, 4)
        } label: {
            Label(
                isStreaming ? "Thinking…" : "Thought",
                systemImage: "brain.head.profile"
            )
            .font(.caption.weight(.medium))
            .foregroundStyle(palette.secondaryText)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(palette.chromeSurface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
    }
}
