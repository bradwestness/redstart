import RedstartCore
import SwiftUI

/// Modal sheet for creating a Git commit via `coreGitCommit`.
struct GitCommitSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    let stagedCount: Int
    let unstagedCount: Int
    let untrackedCount: Int
    let onCommit: (_ message: String, _ stageAll: Bool) async -> GitActionBanner

    @State private var message: String = ""
    @State private var stageAll: Bool = false
    @State private var isSubmitting = false
    @State private var errorMessage: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var canSubmit: Bool {
        let hasMsg = !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let hasChanges = stagedCount > 0 || (stageAll && (unstagedCount > 0 || untrackedCount > 0))
        return hasMsg && hasChanges && !isSubmitting
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("Commit Message") {
                    TextEditor(text: $message)
                        .font(.body)
                        .frame(minHeight: 110)
                        .disabled(isSubmitting)
                }

                Section {
                    Toggle("Stage all changes (git add -A)", isOn: $stageAll)
                        .disabled(isSubmitting)
                    HStack {
                        Text("Ready to commit")
                            .foregroundStyle(palette.secondaryText)
                        Spacer()
                        Text(summaryText)
                            .font(.caption.monospacedDigit().weight(.semibold))
                            .foregroundStyle(palette.primaryText)
                    }
                }

                if let errorMessage {
                    Section {
                        Text(errorMessage)
                            .font(.caption)
                            .foregroundStyle(palette.errText)
                    }
                }
            }
            .navigationTitle("Commit Changes")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                        .disabled(isSubmitting)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button {
                        Task { await submit() }
                    } label: {
                        if isSubmitting {
                            ProgressView().controlSize(.small)
                        } else {
                            Text("Commit")
                        }
                    }
                    .disabled(!canSubmit)
                }
            }
            .onAppear {
                if stagedCount == 0 && (unstagedCount > 0 || untrackedCount > 0) {
                    stageAll = true
                }
            }
        }
        .interactiveDismissDisabled(isSubmitting)
    }

    private var summaryText: String {
        if stageAll {
            let total = stagedCount + unstagedCount + untrackedCount
            return "\(total) change\(total == 1 ? "" : "s")"
        }
        return "\(stagedCount) staged"
    }

    private func submit() async {
        guard !isSubmitting else { return }
        let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        isSubmitting = true
        errorMessage = nil
        let outcome = await onCommit(trimmed, stageAll)
        isSubmitting = false
        if outcome.ok {
            dismiss()
        } else {
            errorMessage = outcome.summary
        }
    }
}

/// Modal sheet for switching local branches or creating a new branch via `coreGitBranch`.
struct GitBranchSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    let meta: CoreGitRepoMeta
    let onBranchAction: (_ action: String, _ name: String) async -> GitActionBanner

    @State private var newBranchName: String = ""
    @State private var isSubmitting = false
    @State private var errorMessage: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        NavigationStack {
            List {
                if let errorMessage {
                    Section {
                        Text(errorMessage)
                            .font(.caption)
                            .foregroundStyle(palette.errText)
                    }
                }

                Section("Create & Switch Branch") {
                    HStack(spacing: 10) {
                        TextField("feat/my-branch", text: $newBranchName)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .font(.subheadline.monospaced())
                            .disabled(isSubmitting)
                        Button("Create") {
                            let name = newBranchName.trimmingCharacters(in: .whitespacesAndNewlines)
                            guard !name.isEmpty else { return }
                            Task { await perform(action: "create", name: name) }
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        .disabled(
                            isSubmitting
                                || newBranchName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        )
                    }
                }

                Section("Local Branches (\(meta.branches.count))") {
                    if meta.branches.isEmpty {
                        Text("No local branches found.")
                            .font(.subheadline)
                            .foregroundStyle(palette.secondaryText)
                    } else {
                        ForEach(meta.branches, id: \.name) { branch in
                            Button {
                                guard !branch.isCurrent else { return }
                                Task { await perform(action: "switch", name: branch.name) }
                            } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: branch.isCurrent ? "checkmark.circle.fill" : "arrow.triangle.branch")
                                        .foregroundStyle(branch.isCurrent ? palette.okText : palette.secondaryText)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(branch.name)
                                            .font(.subheadline.monospaced().weight(branch.isCurrent ? .semibold : .regular))
                                            .foregroundStyle(palette.primaryText)
                                        if let upstream = branch.upstream, !upstream.isEmpty {
                                            Text(upstream)
                                                .font(.caption2)
                                                .foregroundStyle(palette.secondaryText)
                                        }
                                    }
                                    Spacer()
                                    if let ab = WorkspaceFormatters.formatAheadBehind(
                                        ahead: branch.ahead,
                                        behind: branch.behind
                                    ) {
                                        Text(ab)
                                            .font(.caption2.monospacedDigit().weight(.semibold))
                                            .foregroundStyle(palette.infoText)
                                    }
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .disabled(isSubmitting || branch.isCurrent)
                        }
                    }
                }
            }
            .navigationTitle("Branches")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                        .disabled(isSubmitting)
                }
            }
        }
        .interactiveDismissDisabled(isSubmitting)
    }

    private func perform(action: String, name: String) async {
        guard !isSubmitting else { return }
        isSubmitting = true
        errorMessage = nil
        let outcome = await onBranchAction(action, name)
        isSubmitting = false
        if outcome.ok {
            dismiss()
        } else {
            errorMessage = outcome.summary
        }
    }
}

/// Modal sheet for pushing, popping, and dropping stashes via `coreGitStash`.
struct GitStashSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    let meta: CoreGitRepoMeta
    let onStashAction: (
        _ action: String,
        _ message: String?,
        _ includeUntracked: Bool,
        _ stashRef: String?,
        _ confirmed: Bool
    ) async -> GitActionBanner

    @State private var stashMessage: String = ""
    @State private var includeUntracked: Bool = true
    @State private var isSubmitting = false
    @State private var errorMessage: String?
    @State private var pendingDropRef: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }
    private var isDirty: Bool {
        (meta.stagedCount + meta.unstagedCount + meta.untrackedCount) > 0
    }

    var body: some View {
        NavigationStack {
            List {
                if let errorMessage {
                    Section {
                        Text(errorMessage)
                            .font(.caption)
                            .foregroundStyle(palette.errText)
                    }
                }

                Section("Save Working Tree") {
                    TextField("Optional stash note…", text: $stashMessage)
                        .font(.subheadline)
                        .disabled(isSubmitting)
                    Toggle("Include untracked files (-u)", isOn: $includeUntracked)
                        .disabled(isSubmitting)
                    Button {
                        let note = stashMessage.trimmingCharacters(in: .whitespacesAndNewlines)
                        Task {
                            await perform(
                                action: "push",
                                message: note.isEmpty ? nil : note,
                                includeUntracked: includeUntracked,
                                stashRef: nil,
                                confirmed: false
                            )
                        }
                    } label: {
                        HStack {
                            Spacer()
                            if isSubmitting {
                                ProgressView().controlSize(.small)
                            } else {
                                Label("Stash Changes", systemImage: "tray.and.arrow.down")
                                    .font(.subheadline.weight(.semibold))
                            }
                            Spacer()
                        }
                    }
                    .disabled(isSubmitting || !isDirty)
                }

                Section("Saved Stashes (\(meta.stashes.count))") {
                    if meta.stashes.isEmpty {
                        Text("No saved stashes in this repository.")
                            .font(.subheadline)
                            .foregroundStyle(palette.secondaryText)
                    } else {
                        ForEach(meta.stashes, id: \.refName) { entry in
                            VStack(alignment: .leading, spacing: 6) {
                                HStack {
                                    Text(entry.refName)
                                        .font(.caption.monospaced().weight(.semibold))
                                        .foregroundStyle(palette.infoText)
                                    Spacer()
                                    if !entry.age.isEmpty {
                                        Text(entry.age)
                                            .font(.caption2)
                                            .foregroundStyle(palette.secondaryText)
                                    }
                                }
                                Text(entry.message.isEmpty ? "(no message)" : entry.message)
                                    .font(.subheadline)
                                    .foregroundStyle(palette.primaryText)
                                    .lineLimit(2)
                                HStack(spacing: 10) {
                                    Button("Pop") {
                                        Task {
                                            await perform(
                                                action: "pop",
                                                message: nil,
                                                includeUntracked: false,
                                                stashRef: entry.refName,
                                                confirmed: false
                                            )
                                        }
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.small)
                                    .disabled(isSubmitting)

                                    Button("Drop", role: .destructive) {
                                        pendingDropRef = entry.refName
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.small)
                                    .disabled(isSubmitting)
                                }
                            }
                            .padding(.vertical, 4)
                        }
                    }
                }
            }
            .navigationTitle("Stashes")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                        .disabled(isSubmitting)
                }
            }
            .alert(
                "Drop Stash?",
                isPresented: Binding(
                    get: { pendingDropRef != nil },
                    set: { if !$0 { pendingDropRef = nil } }
                ),
                presenting: pendingDropRef
            ) { refName in
                Button("Drop", role: .destructive) {
                    pendingDropRef = nil
                    Task {
                        await perform(
                            action: "drop",
                            message: nil,
                            includeUntracked: false,
                            stashRef: refName,
                            confirmed: true
                        )
                    }
                }
                Button("Cancel", role: .cancel) {
                    pendingDropRef = nil
                }
            } message: { refName in
                Text("Permanently delete \(refName)? This cannot be undone.")
            }
        }
        .interactiveDismissDisabled(isSubmitting)
    }

    private func perform(
        action: String,
        message: String?,
        includeUntracked: Bool,
        stashRef: String?,
        confirmed: Bool
    ) async {
        guard !isSubmitting else { return }
        isSubmitting = true
        errorMessage = nil
        let outcome = await onStashAction(action, message, includeUntracked, stashRef, confirmed)
        isSubmitting = false
        if outcome.ok {
            dismiss()
        } else {
            errorMessage = outcome.summary
        }
    }
}
