import RedstartCore
import SwiftUI

/// Searchable workspace file browser backed by `coreFetchWorkspaceFiles` with VS Code file nesting.
struct WorkspaceFilesTab: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore
    let cwd: String
    let refreshToken: Int
    let onSelectFile: (String) -> Void

    @State private var query: String = ""
    @State private var files: [String] = []
    @State private var nestedGroups: [CoreFileNestingGroup] = []
    @State private var expandedNestedParents: Set<String> = []
    @State private var collapsedNestedParents: Set<String> = []
    @State private var nestedExpandDefault = false
    @State private var excludedCount = 0
    @State private var includeExcluded = false
    @State private var lastLoadedCwd: String?
    @State private var loadFence = SheetLoadFence()
    @State private var loadFailed = false

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var visibleRows: [WorkspaceFileRowItem] {
        WorkspaceFileNesting.flatten(
            files: files,
            nestedGroups: nestedGroups,
            expandedParents: expandedNestedParents,
            expandAll: !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
            nestedExpandDefault: nestedExpandDefault,
            collapsedParents: collapsedNestedParents
        )
    }

    var body: some View {
        VStack(spacing: 0) {
            searchBar
            Divider().overlay(palette.hairline)

            Group {
                if loadFence.isLoading && files.isEmpty {
                    VStack(spacing: 12) {
                        ProgressView()
                        Text("Indexing workspace files…")
                            .font(.subheadline)
                            .foregroundStyle(palette.secondaryText)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if loadFailed && files.isEmpty {
                    ContentUnavailableView {
                        Label("Unable to Load Files", systemImage: "exclamationmark.triangle")
                    } description: {
                        Text("Check that the host is connected and reachable.")
                    } actions: {
                        Button("Retry") {
                            Task { await loadFiles(debounced: false) }
                        }
                        .buttonStyle(.borderedProminent)
                    }
                } else if files.isEmpty {
                    ContentUnavailableView(
                        query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                            ? "No Files Found"
                            : "No Matching Files",
                        systemImage: "folder",
                        description: Text(
                            query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                ? "This workspace directory has no visible files."
                                : "Try a shorter path or filename fragment."
                        )
                    )
                } else {
                    List {
                        Section {
                            ForEach(visibleRows) { row in
                                fileRow(row)
                            }
                        } header: {
                            HStack {
                                Text("\(files.count) file\(files.count == 1 ? "" : "s")")
                                if loadFailed {
                                    Text("· Last refresh failed")
                                        .foregroundStyle(palette.errText)
                                }
                                Spacer()
                            }
                            .font(.caption2.weight(.semibold))
                        }
                    }
                    .listStyle(.insetGrouped)
                    .scrollContentBackground(.hidden)
                }
            }
        }
        .task(id: "\(store.connectionEpoch):\(cwd):\(refreshToken):\(includeExcluded):\(query)") {
            await loadFiles(debounced: !query.isEmpty)
        }
    }

    private var searchBar: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(palette.secondaryText)
            TextField("Filter files by path…", text: $query)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .font(.subheadline)
            if !query.isEmpty {
                Button {
                    query = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
            }
            if excludedCount > 0 || includeExcluded {
                Button {
                    includeExcluded.toggle()
                } label: {
                    Image(systemName: includeExcluded ? "eye" : "eye.slash")
                        .foregroundStyle(includeExcluded ? palette.primary : palette.secondaryText)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(
                    includeExcluded
                        ? "Hide \(excludedCount) excluded files"
                        : "Show \(excludedCount) excluded files"
                )
            }
            if loadFence.isLoading {
                ProgressView().controlSize(.mini)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(palette.hairline, lineWidth: 1))
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
    }

    private func fileRow(_ row: WorkspaceFileRowItem) -> some View {
        let split = WorkspaceFormatters.splitPath(row.path)
        return HStack(spacing: 8) {
            if row.hasNestedChildren {
                Button {
                    if nestedExpandDefault {
                        if collapsedNestedParents.contains(row.path) {
                            collapsedNestedParents.remove(row.path)
                        } else {
                            collapsedNestedParents.insert(row.path)
                        }
                    } else if expandedNestedParents.contains(row.path) {
                        expandedNestedParents.remove(row.path)
                    } else {
                        expandedNestedParents.insert(row.path)
                    }
                } label: {
                    Image(systemName: row.isNestedExpanded ? "chevron.down" : "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(palette.secondaryText)
                        .frame(width: 22, height: 26)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(
                    row.isNestedExpanded
                        ? "Collapse nested files for \(split.fileName)"
                        : "Expand nested files for \(split.fileName)"
                )
            }
            Button {
                onSelectFile(row.path)
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: WorkspaceFormatters.fileIconName(for: row.path))
                        .foregroundStyle(
                            row.isNestedChild ? palette.infoText.opacity(0.75) : palette.infoText
                        )
                        .frame(width: 20)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(split.fileName)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(
                                row.isNestedChild ? palette.primaryText.opacity(0.8) : palette.primaryText
                            )
                            .lineLimit(1)
                        if !split.directory.isEmpty {
                            Text(split.directory)
                                .font(.caption2.monospaced())
                                .foregroundStyle(palette.secondaryText)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                    }
                    Spacer()
                    if row.hasNestedChildren {
                        Text("\(row.nestedCount)")
                            .font(.caption2.monospacedDigit().weight(.semibold))
                            .foregroundStyle(palette.secondaryText)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(palette.tonalFill, in: Capsule())
                    }
                    Image(systemName: "chevron.right")
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText.opacity(0.6))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(.leading, row.isNestedChild ? 24 : 0)
        .listRowBackground(palette.elevatedSurface)
    }

    private func loadFiles(debounced: Bool) async {
        if lastLoadedCwd != nil && lastLoadedCwd != cwd {
            expandedNestedParents = []
            collapsedNestedParents = []
            includeExcluded = false
        }
        lastLoadedCwd = cwd
        if debounced {
            try? await Task.sleep(for: .milliseconds(180))
            guard !Task.isCancelled else { return }
        }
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
        let trimmedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let shouldIncludeExcluded = includeExcluded

        let fetched = await Task.detached {
            coreFetchWorkspaceFilesWithOptions(
                wsUrl: wsUrl,
                token: token,
                cwd: cwd,
                query: trimmedQuery,
                includeExcluded: shouldIncludeExcluded
            )
        }.value

        guard !Task.isCancelled, store.connectionEpoch == epoch else {
            loadFence.abortIfCurrent(seq: seq)
            return
        }
        guard loadFence.finishIfCurrent(seq: seq) else { return }

        if let fetched {
            files = fetched.files
            nestedGroups = fetched.nestedChildren
            nestedExpandDefault = fetched.nestedExpandDefault
            excludedCount = Int(fetched.excludedCount)
            loadFailed = false
        } else {
            loadFailed = true
        }
    }
}
