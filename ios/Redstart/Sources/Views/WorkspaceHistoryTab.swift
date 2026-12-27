import RedstartCore
import SwiftUI

/// Git commit history tab backed by `coreFetchGitHistory` with an opt-in Checkpoints toggle.
struct WorkspaceHistoryTab: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore
    let cwd: String
    let refreshToken: Int
    let onSelectCommit: (CoreGitGraphCommit) -> Void

    @State private var history: CoreGitHistory?
    @State private var includeCheckpoints = false
    @State private var loadFence = SheetLoadFence()
    @State private var loadFailed = false

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        VStack(spacing: 0) {
            filterHeader
            Divider().overlay(palette.hairline)

            Group {
                if loadFence.isLoading && history == nil {
                    VStack(spacing: 12) {
                        ProgressView()
                        Text("Loading Git history…")
                            .font(.subheadline)
                            .foregroundStyle(palette.secondaryText)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if loadFailed && history == nil {
                    ContentUnavailableView {
                        Label("Unable to Load History", systemImage: "exclamationmark.triangle")
                    } description: {
                        Text("Check that the host is connected and reachable.")
                    } actions: {
                        Button("Retry") {
                            Task { await loadHistory() }
                        }
                        .buttonStyle(.borderedProminent)
                    }
                } else if let history, !history.isRepo {
                    ContentUnavailableView(
                        "Not a Git Repository",
                        systemImage: "clock.arrow.circlepath",
                        description: Text("No commit history is available for this directory.")
                    )
                } else if let history, history.commits.isEmpty {
                    ContentUnavailableView(
                        "No Commits Yet",
                        systemImage: "clock.arrow.circlepath",
                        description: Text("Commits in this repository will appear here.")
                    )
                } else if let history {
                    let sharedMaxLanes = max(1, history.maxLanes)
                    let railWidth = GitRailGeometry.canvasWidth(lanes: sharedMaxLanes)
                    ScrollView {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text("\(history.commits.count) commit\(history.commits.count == 1 ? "" : "s")")
                                    .textCase(.uppercase)
                                if loadFailed {
                                    Text("· Last refresh failed")
                                        .foregroundStyle(palette.errText)
                                }
                                Spacer()
                            }
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(palette.secondaryText)
                            .padding(.horizontal, 4)

                            LazyVStack(alignment: .leading, spacing: 0) {
                                ForEach(Array(history.commits.enumerated()), id: \.element.hash) { idx, commit in
                                    commitRow(
                                        commit,
                                        maxLanes: sharedMaxLanes,
                                        railWidth: railWidth,
                                        railPalette: history.railPalette,
                                        showBottomDivider: idx < history.commits.count - 1
                                    )
                                }
                            }
                            .background(
                                palette.elevatedSurface,
                                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                            )
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .stroke(palette.hairline, lineWidth: 1)
                            )
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 12)
                    }
                    .background(palette.canvas)
                }
            }
        }
        .task(id: "\(store.connectionEpoch):\(cwd):\(refreshToken):\(includeCheckpoints)") {
            await loadHistory()
        }
    }

    private var filterHeader: some View {
        HStack(spacing: 10) {
            Button {
                includeCheckpoints.toggle()
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: includeCheckpoints ? "checkmark.circle.fill" : "circle")
                        .foregroundStyle(includeCheckpoints ? palette.primary : palette.secondaryText)
                    Text("Checkpoints")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(includeCheckpoints ? palette.primaryText : palette.secondaryText)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(
                    includeCheckpoints ? palette.primaryContainer : palette.elevatedSurface,
                    in: Capsule()
                )
                .overlay(Capsule().stroke(palette.hairline, lineWidth: 1))
            }
            .buttonStyle(.plain)

            Spacer()

            if loadFence.isLoading {
                ProgressView().controlSize(.mini)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private func commitRow(
        _ commit: CoreGitGraphCommit,
        maxLanes: Int32,
        railWidth: CGFloat,
        railPalette: [String],
        showBottomDivider: Bool
    ) -> some View {
        let railRow = GitRailGeometry.resolveRow(for: commit, maxLanes: maxLanes)

        return Button {
            onSelectCommit(commit)
        } label: {
            HStack(alignment: .center, spacing: 8) {
                GitCommitRailCanvas(
                    row: railRow,
                    railPaletteHex: railPalette,
                    surfaceColor: palette.elevatedSurface
                )

                VStack(alignment: .leading, spacing: 4) {
                    Text(commit.subject.isEmpty ? "(no commit message)" : commit.subject)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.primaryText)
                        .lineLimit(2)

                    if !commit.refs.isEmpty {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 6) {
                                ForEach(commit.refs, id: \.self) { ref in
                                    Text(ref)
                                        .font(.caption2.monospaced().weight(.semibold))
                                        .foregroundStyle(palette.infoText)
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 2)
                                        .background(palette.infoText.opacity(0.14), in: Capsule())
                                }
                            }
                        }
                    }

                    HStack(spacing: 6) {
                        Text(commit.shortHash)
                            .font(.caption2.monospaced().weight(.semibold))
                            .foregroundStyle(palette.secondaryText)
                        Text(commit.author)
                            .font(.caption2)
                            .foregroundStyle(palette.secondaryText)
                            .lineLimit(1)
                        let age = WorkspaceFormatters.formatCommitAge(timestampSeconds: commit.timestamp)
                        if !age.isEmpty {
                            Text("· \(age)")
                                .font(.caption2)
                                .foregroundStyle(palette.secondaryText)
                        }
                    }
                }
                .padding(.vertical, 10)

                Spacer(minLength: 4)

                Image(systemName: "chevron.right")
                    .font(.caption2)
                    .foregroundStyle(palette.secondaryText.opacity(0.6))
                    .padding(.trailing, 12)
            }
            .padding(.leading, 6)
            .fixedSize(horizontal: false, vertical: true)
            .overlay(alignment: .bottom) {
                if showBottomDivider {
                    Divider()
                        .overlay(palette.hairline)
                        .padding(.leading, railWidth + 14)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func loadHistory() async {
        guard let host = store.activeHost else {
            loadFailed = true
            loadFence.isLoading = false
            return
        }
        let seq = loadFence.beginLoad()
        let epoch = store.connectionEpoch
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let cwd = cwd
        let checkpoints = includeCheckpoints

        let fetched = await Task.detached {
            coreFetchGitHistory(
                wsUrl: wsUrl,
                token: token,
                cwd: cwd,
                path: nil,
                includeCheckpoints: checkpoints
            )
        }.value

        guard !Task.isCancelled, store.connectionEpoch == epoch else {
            loadFence.abortIfCurrent(seq: seq)
            return
        }
        guard loadFence.finishIfCurrent(seq: seq) else { return }

        if let fetched {
            history = fetched
            loadFailed = false
        } else {
            loadFailed = true
        }
    }
}
