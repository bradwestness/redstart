import RedstartCore
import SwiftUI

/// Compact repository header bar for `WorkspaceChangesTab` (branch pill, commit, sync, stash).
struct WorkspaceRepoToolbar: View {
    let status: CoreGitStatus
    let repoMeta: CoreGitRepoMeta?
    let isMutating: Bool
    let isClean: Bool
    let palette: RedstartPalette
    let onOpenBranches: () -> Void
    let onOpenCommit: () -> Void
    let onFetch: () -> Void
    let onPull: () -> Void
    let onRequestPush: () -> Void
    let onOpenStash: () -> Void

    var body: some View {
        let branchTitle = repoMeta?.branch
            ?? status.branch
            ?? (repoMeta?.detached == true ? "HEAD (detached)" : "HEAD")
        let ahead = repoMeta?.ahead ?? status.ahead
        let behind = repoMeta?.behind ?? status.behind
        let stashCount = repoMeta?.stashes.count ?? 0

        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Button(action: onOpenBranches) {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.triangle.branch")
                            .foregroundStyle(palette.primary)
                        Text(branchTitle)
                            .font(.subheadline.monospaced().weight(.semibold))
                            .foregroundStyle(palette.primaryText)
                            .lineLimit(1)
                        if let ab = WorkspaceFormatters.formatAheadBehind(ahead: ahead, behind: behind) {
                            Text(ab)
                                .font(.caption2.monospacedDigit().weight(.semibold))
                                .foregroundStyle(palette.infoText)
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(palette.tonalFill, in: Capsule())
                }
                .buttonStyle(.plain)
                .disabled(isMutating || repoMeta == nil)

                Spacer()

                if isMutating {
                    ProgressView().controlSize(.small)
                }
            }

            HStack(spacing: 8) {
                Button(action: onOpenCommit) {
                    HStack(spacing: 5) {
                        Image(systemName: "checkmark.seal.fill")
                        Text("Commit")
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.white)
                }
                .buttonStyle(.borderedProminent)
                .tint(palette.primary)
                .controlSize(.small)
                .disabled(isMutating || isClean)

                Menu {
                    Button(action: onFetch) {
                        Label("Fetch (--prune)", systemImage: "arrow.down.circle")
                    }
                    Button(action: onPull) {
                        Label("Pull (--ff-only)", systemImage: "arrow.down.to.line")
                    }
                    Divider()
                    Button(action: onRequestPush) {
                        Label("Push…", systemImage: "arrow.up.circle")
                    }
                    .disabled(repoMeta == nil)
                } label: {
                    Label("Sync", systemImage: "arrow.triangle.2.circlepath")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(isMutating)

                Button(action: onOpenStash) {
                    Label(
                        stashCount > 0 ? "Stash (\(stashCount))" : "Stash",
                        systemImage: "tray.full"
                    )
                    .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(isMutating || repoMeta == nil)
            }
        }
        .padding(.vertical, 4)
    }
}

/// Dismissible feedback banner for `/workspace/git/*` action results with safe PR/MR links.
struct WorkspaceActionBannerView: View {
    let banner: GitActionBanner
    let palette: RedstartPalette
    let onDismiss: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: banner.ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(banner.ok ? palette.okText : palette.errText)
                Text(banner.summary)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(banner.ok ? palette.okText : palette.errText)
                Spacer()
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
            }
            ForEach(banner.safeRemoteUrls, id: \.url) { item in
                if let url = URL(string: item.url) {
                    Link(destination: url) {
                        Label(item.label.isEmpty ? item.url : item.label, systemImage: "arrow.up.right.square")
                            .font(.caption.weight(.semibold))
                    }
                }
            }
        }
    }
}

/// Single file row in Staged / Changes / Untracked sections with stage/unstage and swipe discard.
struct WorkspaceGitChangeRow: View {
    let item: GitChangeRowItem
    let isMutating: Bool
    let palette: RedstartPalette
    let onOpenPreview: () -> Void
    let onToggleStage: () -> Void
    let onRequestDiscard: () -> Void

    var body: some View {
        let split = WorkspaceFormatters.splitPath(item.file.path)
        let badgeColor = WorkspaceFormatters.badgeColor(for: item.badgeCode, palette: palette)

        HStack(spacing: 10) {
            Button(action: onOpenPreview) {
                HStack(spacing: 10) {
                    Text(item.badgeCode)
                        .font(.caption2.monospaced().weight(.bold))
                        .foregroundStyle(badgeColor)
                        .frame(width: 20, height: 20)
                        .background(badgeColor.opacity(0.14), in: RoundedRectangle(cornerRadius: 5))

                    VStack(alignment: .leading, spacing: 2) {
                        Text(split.fileName)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(
                                (item.file.generated || item.file.vendored)
                                    ? palette.primaryText.opacity(0.78)
                                    : palette.primaryText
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

                    if item.file.generated {
                        Text("GEN")
                            .font(.caption2.monospaced().weight(.semibold))
                            .foregroundStyle(palette.secondaryText)
                            .padding(.horizontal, 4)
                            .padding(.vertical, 1)
                            .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 4))
                    }
                    if item.file.vendored {
                        Text("VENDOR")
                            .font(.caption2.monospaced().weight(.semibold))
                            .foregroundStyle(palette.secondaryText)
                            .padding(.horizontal, 4)
                            .padding(.vertical, 1)
                            .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 4))
                    }

                    if item.file.binary {
                        Text("BIN")
                            .font(.caption2.monospaced().weight(.semibold))
                            .foregroundStyle(palette.secondaryText)
                    } else if item.file.added > 0 || item.file.removed > 0 {
                        HStack(spacing: 4) {
                            if item.file.added > 0 {
                                Text("+\(item.file.added)")
                                    .foregroundStyle(palette.okText)
                            }
                            if item.file.removed > 0 {
                                Text("-\(item.file.removed)")
                                    .foregroundStyle(palette.errText)
                            }
                        }
                        .font(.caption2.monospacedDigit().weight(.semibold))
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Button(action: onToggleStage) {
                Image(systemName: item.canUnstage ? "minus.circle" : "plus.circle")
                    .foregroundStyle(item.canUnstage ? palette.warnText : palette.okText)
            }
            .buttonStyle(.plain)
            .disabled(isMutating)
            .accessibilityLabel(item.canUnstage ? "Unstage \(split.fileName)" : "Stage \(split.fileName)")
        }
        .listRowBackground(palette.elevatedSurface)
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            if item.canDiscard && !isMutating {
                Button(role: .destructive, action: onRequestDiscard) {
                    Label("Discard", systemImage: "arrow.uturn.backward")
                }
                .disabled(isMutating)
            }
        }
    }
}
