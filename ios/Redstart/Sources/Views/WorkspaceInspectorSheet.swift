import RedstartCore
import SwiftUI

/// Three-tab Workspace & Git Inspector sheet (`Changes | Files | History`) for the active session workspace.
struct WorkspaceInspectorSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss
    @Bindable var store: RedstartAppStore

    @State private var selectedTab: WorkspaceInspectorTab = {
        #if DEBUG
        if let tab = DebugDemoLaunchConfig.fromEnvironment()?.workspaceTab {
            return tab
        }
        #endif
        return .changes
    }()
    @State private var refreshToken: Int = 0
    @State private var activePreview: WorkspacePreviewTarget?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var effectiveCwd: String {
        WorkspaceFormatters.effectiveCwd(store.activeCwd)
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                VStack(spacing: 8) {
                    Picker("Inspector Tab", selection: $selectedTab) {
                        ForEach(WorkspaceInspectorTab.allCases) { tab in
                            Text(tab.label).tag(tab)
                        }
                    }
                    .pickerStyle(.segmented)

                    HStack(spacing: 6) {
                        Image(systemName: "folder.fill")
                            .font(.caption2)
                            .foregroundStyle(palette.folderIcon)
                        Text(effectiveCwd)
                            .font(.caption2.monospaced())
                            .foregroundStyle(palette.secondaryText)
                            .lineLimit(1)
                            .truncationMode(.head)
                        Spacer()
                    }

                    LazyVGrid(
                        columns: [GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8)],
                        spacing: 8
                    ) {
                        Button {
                            store.activeUtilitySheet = .privateShell
                        } label: {
                            Label("Private Shell", systemImage: "terminal")
                                .font(.caption.weight(.semibold))
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Button {
                            store.activeUtilitySheet = .virtualBrowser
                        } label: {
                            Label("Virtual Browser", systemImage: "globe")
                                .font(.caption.weight(.semibold))
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Button {
                            store.activeUtilitySheet = .dynamicPanels
                        } label: {
                            Label("Panels", systemImage: "rectangle.3.group")
                                .font(.caption.weight(.semibold))
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Button {
                            store.activeUtilitySheet = .schedules
                        } label: {
                            Label("Schedules", systemImage: "calendar.badge.clock")
                                .font(.caption.weight(.semibold))
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.top, 8)
                .padding(.bottom, 10)
                .background(palette.chromeSurface)

                Divider().overlay(palette.hairline)

                switch selectedTab {
                case .changes:
                    WorkspaceChangesTab(
                        store: store,
                        cwd: effectiveCwd,
                        refreshToken: refreshToken,
                        onSelectDiff: { path in
                            activePreview = .workingDiff(path: path)
                        },
                        onSelectFile: { path in
                            activePreview = .file(path: path)
                        }
                    )
                case .files:
                    WorkspaceFilesTab(
                        store: store,
                        cwd: effectiveCwd,
                        refreshToken: refreshToken
                    ) { path in
                        activePreview = .file(path: path)
                    }
                case .history:
                    WorkspaceHistoryTab(
                        store: store,
                        cwd: effectiveCwd,
                        refreshToken: refreshToken
                    ) { commit in
                        activePreview = .commitDiff(
                            hash: commit.hash,
                            shortHash: commit.shortHash,
                            subject: commit.subject
                        )
                    }
                case .diagnostics:
                    WorkspaceLspDiagnosticsTab(
                        store: store,
                        cwd: effectiveCwd,
                        refreshToken: refreshToken
                    ) { path in
                        activePreview = .file(path: path)
                    }
                }
            }
            .background(palette.canvas)
            .navigationTitle("Workspace & Git")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        refreshToken &+= 1
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .accessibilityLabel("Refresh Workspace")
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .sheet(item: $activePreview) { target in
            WorkspacePreviewSheet(
                store: store,
                target: target,
                cwd: effectiveCwd
            )
        }
    }
}
