import Foundation
import RedstartCore

/// Identifies the active connection epoch, host profile, and normalized workspace directory
/// for fencing async Git loads and mutations across reconnects, host switches, and session switches.
struct WorkspaceOperationContext: Equatable, Sendable {
    let epoch: UInt64
    let hostId: String?
    let cwd: String

    var taskKey: String {
        "\(epoch):\(hostId ?? ""):\(cwd)"
    }
}

/// Resolved non-force `git push` parameters derived from `CoreGitRepoMeta`.
/// Matches Redstart Web UI and Android: branches with an existing upstream pass `remote: nil`
/// and `setUpstream: false` so the server executes `git push` to the configured tracking upstream.
struct GitPushPlan: Equatable, Sendable {
    let branchLabel: String
    let upstream: String?
    let remote: String?
    let setUpstream: Bool

    var confirmationMessage: String {
        if let upstream {
            return "Push '\(branchLabel)' to \(upstream)?"
        }
        return "Push '\(branchLabel)' and set upstream on \(remote ?? "origin")?"
    }

    static func resolve(meta: CoreGitRepoMeta, fallbackBranch: String? = nil) -> GitPushPlan {
        let branch = [meta.branch, fallbackBranch]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty } ?? "HEAD"
        let trimmedUpstream = meta.upstream?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedUpstream = (trimmedUpstream?.isEmpty == false) ? trimmedUpstream : nil
        let needsUpstream = resolvedUpstream == nil
        let firstRemote = meta.remotes
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty }
        return GitPushPlan(
            branchLabel: branch,
            upstream: resolvedUpstream,
            remote: needsUpstream ? firstRemote : nil,
            setUpstream: needsUpstream
        )
    }
}

/// Monotonic token-fenced lock for working-tree Git mutations.
/// Prevents overlapping mutations across both the mutation RPC and its post-mutation status/meta
/// reload, and ensures a stale completion from an earlier epoch, host, or workspace directory never
/// clears a newer mutation's lock or overwrites current UI state.
struct GitMutationFence: Equatable, Sendable {
    private(set) var activeToken: UInt64?
    private(set) var nextToken: UInt64 = 0

    var isMutating: Bool { activeToken != nil }

    mutating func tryBegin() -> UInt64? {
        guard activeToken == nil else { return nil }
        nextToken &+= 1
        let token = nextToken
        activeToken = token
        return token
    }

    /// Releases the lock when the workspace context (epoch, host, or cwd) changes so the new
    /// context is not blocked by an abandoned request from the previous context.
    mutating func resetForContextChange() {
        activeToken = nil
    }

    /// Returns `true` only while `token` still owns the lock and `startedContext` still matches
    /// `currentContext`, leaving the lock held across post-mutation state reloads.
    func isCurrent(
        token: UInt64,
        startedContext: WorkspaceOperationContext,
        currentContext: WorkspaceOperationContext
    ) -> Bool {
        activeToken == token && startedContext == currentContext
    }

    /// Releases the lock if `token` still owns it (safe to invoke from `defer` after `finish`).
    mutating func release(token: UInt64) {
        if activeToken == token {
            activeToken = nil
        }
    }

    /// Completes a mutation for `token`, clearing the lock only if `token` still owns it, and
    /// returning `true` only when `token` still owned the lock and `startedContext` still matches
    /// `currentContext`.
    @discardableResult
    mutating func finish(
        token: UInt64,
        startedContext: WorkspaceOperationContext,
        currentContext: WorkspaceOperationContext
    ) -> Bool {
        let ownsLock = activeToken == token
        if ownsLock {
            activeToken = nil
        }
        return ownsLock && startedContext == currentContext
    }
}
