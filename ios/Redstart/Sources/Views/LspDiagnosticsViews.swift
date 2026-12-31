import SwiftUI

/// Workspace Inspector tab displaying live LSP server status and filterable diagnostics.
struct WorkspaceLspDiagnosticsTab: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore
    let cwd: String
    let refreshToken: Int
    let onSelectFile: (String) -> Void

    @State private var status: LspWorkspaceStatusPayload?
    @State private var snapshot: LspDiagnosticsPayload?
    @State private var severityFilter: LspSeverityLevel?
    @State private var isLoading = true
    @State private var errorMessage: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var filteredItems: [LspDiagnosticEntry] {
        LspDiagnosticsHelper.filter(items: snapshot?.items ?? [], severityFilter: severityFilter)
    }

    var body: some View {
        VStack(spacing: 0) {
            statusHeader

            if isLoading && snapshot == nil {
                ProgressView("Querying language server…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let errorMessage, snapshot == nil {
                ContentUnavailableView(
                    "LSP Unavailable",
                    systemImage: "exclamationmark.triangle",
                    description: Text(errorMessage)
                )
            } else if snapshot?.available == false {
                if let server = status?.availableServer, !server.isEmpty {
                    ContentUnavailableView(
                        "Language Server Ready",
                        systemImage: "checkmark.circle",
                        description: Text("\(server) is available for \(status?.detectedLanguage ?? "this workspace"). Open a source file or tap Refresh to collect diagnostics.")
                    )
                } else {
                    ContentUnavailableView(
                        "No Language Server Active",
                        systemImage: "chevron.left.forwardslash.chevron.right",
                        description: Text(
                            status?.detectedLanguage.map { "Detected \($0), but no matching LSP binary was found on the host." }
                                ?? "Open a supported workspace (Rust, TypeScript, Python, Go, Kotlin, C/C++, or Terrane) to inspect diagnostics."
                        )
                    )
                }
            } else if filteredItems.isEmpty {
                ContentUnavailableView(
                    "Clean Diagnostics",
                    systemImage: "checkmark.seal.fill",
                    description: Text("No diagnostics reported for this filter.")
                )
            } else {
                List {
                    ForEach(filteredItems) { item in
                        Button {
                            onSelectFile(item.path)
                        } label: {
                            diagnosticRow(item)
                        }
                        .buttonStyle(.plain)
                    }
                }
                .listStyle(.plain)
            }
        }
        .task(id: "\(store.connectionEpoch):\(cwd):\(refreshToken)") {
            await loadDiagnostics()
        }
    }

    private var statusHeader: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                if let server = snapshot?.serverName ?? status?.availableServer {
                    Label(server, systemImage: "cpu")
                        .font(.caption.monospaced().weight(.semibold))
                        .foregroundStyle(palette.infoText)
                } else if let lang = status?.detectedLanguage {
                    Text(lang)
                        .font(.caption.monospaced())
                        .foregroundStyle(palette.secondaryText)
                }
                Spacer()
                if let snapshot {
                    if snapshot.totalErrors > 0 {
                        countPill("\(snapshot.totalErrors) err", color: palette.errText)
                    }
                    if snapshot.totalWarnings > 0 {
                        countPill("\(snapshot.totalWarnings) warn", color: palette.warnText)
                    }
                }
            }

            HStack(spacing: 6) {
                filterChip("All", selected: severityFilter == nil) { severityFilter = nil }
                filterChip("Errors", selected: severityFilter == .error) { severityFilter = .error }
                filterChip("Warnings", selected: severityFilter == .warning) { severityFilter = .warning }
                Spacer()
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(palette.chromeSurface)
        .overlay(alignment: .bottom) { Divider().overlay(palette.hairline) }
    }

    private func filterChip(_ title: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(title, action: action)
            .font(.caption2.weight(.semibold))
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(selected ? palette.primary : palette.tonalFill, in: Capsule())
            .foregroundStyle(selected ? palette.onPrimary : palette.primaryText)
            .buttonStyle(.plain)
    }

    private func countPill(_ text: String, color: Color) -> some View {
        Text(text)
            .font(.caption2.monospacedDigit().weight(.semibold))
            .foregroundStyle(color)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(color.opacity(0.14), in: Capsule())
    }

    private func diagnosticRow(_ item: LspDiagnosticEntry) -> some View {
        let color = severityColor(item.severity)
        return HStack(alignment: .top, spacing: 8) {
            Image(systemName: item.severity.systemImage)
                .font(.caption)
                .foregroundStyle(color)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(item.path)
                        .font(.caption.monospaced().weight(.semibold))
                        .foregroundStyle(palette.primaryText)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(":\(item.line):\(item.col)")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(palette.secondaryText)
                }
                Text(item.message)
                    .font(.caption)
                    .foregroundStyle(palette.primaryText)
                    .fixedSize(horizontal: false, vertical: true)
                if let code = item.code, !code.isEmpty {
                    Text([item.source, code].compactMap { $0 }.joined(separator: " · "))
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                }
            }
        }
        .padding(.vertical, 3)
    }

    private func severityColor(_ severity: LspSeverityLevel) -> Color {
        switch severity {
        case .error: palette.errText
        case .warning: palette.warnText
        case .information: palette.infoText
        case .hint: palette.secondaryText
        }
    }

    private func loadDiagnostics() async {
        guard let host = store.activeHost else {
            isLoading = false
            return
        }
        isLoading = true
        errorMessage = nil
        async let statusRes = LspDiagnosticsClient.shared.fetchStatus(
            wsUrl: host.baseUrl,
            token: store.activeToken,
            cwd: cwd
        )
        async let diagRes = LspDiagnosticsClient.shared.fetchDiagnostics(
            wsUrl: host.baseUrl,
            token: store.activeToken,
            cwd: cwd
        )
        if case .success(let st) = await statusRes {
            status = st
        }
        switch await diagRes {
        case .success(let snap):
            snapshot = snap
        case .failure(let err):
            errorMessage = err.localizedDescription
        }
        isLoading = false
    }
}

/// Compact per-file LSP diagnostics banner displayed inside `WorkspacePreviewSheet`.
struct FileLspDiagnosticsBanner: View {
    @Bindable var store: RedstartAppStore
    let cwd: String
    let filePath: String
    let palette: RedstartPalette

    @State private var items: [LspDiagnosticEntry] = []
    @State private var expanded = false

    var body: some View {
        Group {
            if !items.isEmpty {
                let errCount = items.filter { $0.severity == .error }.count
                let warnCount = items.filter { $0.severity == .warning }.count
                let accent = errCount > 0 ? palette.errText : palette.warnText

                VStack(alignment: .leading, spacing: 6) {
                    Button {
                        expanded.toggle()
                    } label: {
                        HStack(spacing: 8) {
                            Image(systemName: errCount > 0 ? "xmark.octagon.fill" : "exclamationmark.triangle.fill")
                                .foregroundStyle(accent)
                            Text(LspDiagnosticsHelper.summaryBadge(errors: errCount, warnings: warnCount) ?? "\(items.count) diagnostics")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(palette.primaryText)
                            Spacer()
                            Image(systemName: expanded ? "chevron.up" : "chevron.down")
                                .font(.caption2)
                                .foregroundStyle(palette.secondaryText)
                        }
                    }
                    .buttonStyle(.plain)

                    if expanded {
                        ForEach(items.prefix(12)) { item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("L\(item.line)")
                                    .font(.caption2.monospacedDigit().weight(.semibold))
                                    .foregroundStyle(item.severity == .error ? palette.errText : palette.warnText)
                                Text(item.message)
                                    .font(.caption2)
                                    .foregroundStyle(palette.primaryText)
                            }
                        }
                    }
                }
                .padding(10)
                .background(accent.opacity(0.10), in: RoundedRectangle(cornerRadius: 10))
                .overlay(RoundedRectangle(cornerRadius: 10).stroke(accent.opacity(0.28), lineWidth: 1))
            }
        }
        .task(id: "\(store.connectionEpoch):\(cwd):\(filePath)") {
            guard let host = store.activeHost else { return }
            if case .success(let payload) = await LspDiagnosticsClient.shared.fetchDiagnostics(
                wsUrl: host.baseUrl,
                token: store.activeToken,
                cwd: cwd,
                filePath: filePath
            ) {
                items = LspDiagnosticsHelper.diagnostics(forFile: filePath, in: payload)
            }
        }
    }
}
