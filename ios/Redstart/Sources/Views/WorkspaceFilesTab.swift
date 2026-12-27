import RedstartCore
import SwiftUI

/// Searchable workspace file browser backed by `coreFetchFiles`.
struct WorkspaceFilesTab: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore
    let cwd: String
    let refreshToken: Int
    let onSelectFile: (String) -> Void

    @State private var query: String = ""
    @State private var files: [String] = []
    @State private var loadFence = SheetLoadFence()
    @State private var loadFailed = false

    private var palette: RedstartPalette { .forScheme(colorScheme) }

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
                            ForEach(files, id: \.self) { path in
                                fileRow(path)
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
        .task(id: "\(store.connectionEpoch):\(cwd):\(refreshToken):\(query)") {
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

    private func fileRow(_ path: String) -> some View {
        let split = WorkspaceFormatters.splitPath(path)
        return Button {
            onSelectFile(path)
        } label: {
            HStack(spacing: 10) {
                Image(systemName: WorkspaceFormatters.fileIconName(for: path))
                    .foregroundStyle(palette.infoText)
                    .frame(width: 20)
                VStack(alignment: .leading, spacing: 2) {
                    Text(split.fileName)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.primaryText)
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
                Image(systemName: "chevron.right")
                    .font(.caption2)
                    .foregroundStyle(palette.secondaryText.opacity(0.6))
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .listRowBackground(palette.elevatedSurface)
    }

    private func loadFiles(debounced: Bool) async {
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

        let fetched = await Task.detached {
            coreFetchFiles(wsUrl: wsUrl, token: token, cwd: cwd, query: trimmedQuery)
        }.value

        guard !Task.isCancelled, store.connectionEpoch == epoch else {
            loadFence.abortIfCurrent(seq: seq)
            return
        }
        guard loadFence.finishIfCurrent(seq: seq) else { return }

        if let fetched {
            files = fetched
            loadFailed = false
        } else {
            loadFailed = true
        }
    }
}
