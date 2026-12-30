import Foundation

/// Git worktree metadata returned by `/workspace/worktrees` and `/api/worktrees`.
struct GitWorktreeInfo: Codable, Equatable, Identifiable, Sendable {
    let path: String
    let mainRepoPath: String
    let branch: String?
    let headSha: String
    let isMain: Bool
    let isManaged: Bool
    let isDirty: Bool
    let isMerged: Bool
    let baseRef: String?
    let ahead: UInt32
    let behind: UInt32
    let locked: Bool
    let prunable: Bool

    var id: String { path }

    enum CodingKeys: String, CodingKey {
        case path
        case mainRepoPath = "main_repo_path"
        case branch
        case headSha = "head_sha"
        case isMain = "is_main"
        case isManaged = "is_managed"
        case isDirty = "is_dirty"
        case isMerged = "is_merged"
        case baseRef = "base_ref"
        case ahead
        case behind
        case locked
        case prunable
    }
}

struct WorktreeListResponse: Codable, Equatable, Sendable {
    let isRepo: Bool
    let mainRepoPath: String?
    let defaultBaseRef: String?
    let worktrees: [GitWorktreeInfo]

    enum CodingKeys: String, CodingKey {
        case isRepo = "is_repo"
        case mainRepoPath = "main_repo_path"
        case defaultBaseRef = "default_base_ref"
        case worktrees
    }
}

struct CreateWorktreeResponse: Codable, Equatable, Sendable {
    let worktree: GitWorktreeInfo
}

struct CleanupWorktreeResponse: Codable, Equatable, Sendable {
    let removedPath: String
    let mainRepoPath: String
    let deletedBranch: String?
    let pruned: Bool
    let branchDeleteWarning: String?

    enum CodingKeys: String, CodingKey {
        case removedPath = "removed_path"
        case mainRepoPath = "main_repo_path"
        case deletedBranch = "deleted_branch"
        case pruned
        case branchDeleteWarning = "branch_delete_warning"
    }
}

struct AllWorktreesResponse: Codable, Equatable, Sendable {
    let worktrees: [GitWorktreeInfo]
}

enum WorktreeDisplayHelper {
    static func displayTitle(for wt: GitWorktreeInfo) -> String {
        if let branch = wt.branch?.trimmingCharacters(in: .whitespacesAndNewlines), !branch.isEmpty {
            return branch
        }
        return shortDirName(wt.path)
    }

    static func shortDirName(_ path: String) -> String {
        let trimmed = path.trimmingCharacters(in: CharacterSet(charactersIn: "/\\ "))
        if let last = trimmed.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last, !last.isEmpty {
            return String(last)
        }
        return path
    }

    static func statusSummary(for wt: GitWorktreeInfo) -> String {
        var badges: [String] = []
        if wt.isDirty {
            badges.append("Dirty")
        } else if wt.isMerged {
            badges.append("Merged")
        } else {
            badges.append("Clean")
        }
        if wt.ahead > 0 {
            badges.append("+\(wt.ahead)")
        }
        if wt.behind > 0 {
            badges.append("-\(wt.behind)")
        }
        if wt.locked {
            badges.append("Locked")
        }
        return badges.joined(separator: " · ")
    }
}
