import Foundation
import RedstartCore

// MARK: - Worktree Teleport Models

struct FleetTeleportRequestPayload: Codable, Equatable, Sendable {
    let targetHostId: String
    let cwd: String
    let sessionId: String?
    let sourceAgentId: String?
    let targetAgentId: String?
    let destRepoPath: String?
    let includeWip: Bool
    let includeCheckpoints: Bool
    let handoffSession: Bool
    let branchHint: String?

    enum CodingKeys: String, CodingKey {
        case targetHostId = "target_host_id"
        case cwd
        case sessionId = "session_id"
        case sourceAgentId = "source_agent_id"
        case targetAgentId = "target_agent_id"
        case destRepoPath = "dest_repo_path"
        case includeWip = "include_wip"
        case includeCheckpoints = "include_checkpoints"
        case handoffSession = "handoff_session"
        case branchHint = "branch_hint"
    }
}

struct FleetTeleportResult: Codable, Equatable, Sendable {
    let hostId: String
    let hostName: String
    let hostWebUrl: String
    let isSelf: Bool
    let agentId: String?
    let sessionId: String?
    let draftId: String?
    let handoffPrompt: String?
    let destRepoPath: String
    let worktreePath: String
    let branch: String
    let headSha: String
    let wipApplied: Bool
    let importedCheckpoints: Int
    let bundleBytes: Int
    let filesChangedSummary: String?
    let jumpUrl: String?

    enum CodingKeys: String, CodingKey {
        case hostId = "host_id"
        case hostName = "host_name"
        case hostWebUrl = "host_web_url"
        case isSelf = "is_self"
        case agentId = "agent_id"
        case sessionId = "session_id"
        case draftId = "draft_id"
        case handoffPrompt = "handoff_prompt"
        case destRepoPath = "dest_repo_path"
        case worktreePath = "worktree_path"
        case branch
        case headSha = "head_sha"
        case wipApplied = "wip_applied"
        case importedCheckpoints = "imported_checkpoints"
        case bundleBytes = "bundle_bytes"
        case filesChangedSummary = "files_changed_summary"
        case jumpUrl = "jump_url"
    }
}

// MARK: - Fleet Matrix Verify Models

struct MatrixCommandPresetItem: Codable, Equatable, Identifiable, Sendable {
    let label: String
    let command: String

    var id: String { "\(label):\(command)" }
}

struct MatrixTargetHostItem: Codable, Equatable, Identifiable, Sendable {
    let hostId: String
    let hostName: String
    let hostWebUrl: String
    let isSelf: Bool
    let online: Bool
    let os: String
    let arch: String
    let hasRepo: Bool
    let repoPath: String?
    let agents: [String]

    var id: String { hostId }

    enum CodingKeys: String, CodingKey {
        case hostId = "host_id"
        case hostName = "host_name"
        case hostWebUrl = "host_web_url"
        case isSelf = "is_self"
        case online
        case os
        case arch
        case hasRepo = "has_repo"
        case repoPath = "repo_path"
        case agents
    }
}

struct MatrixTargetsPayload: Codable, Equatable, Sendable {
    let selfHostId: String
    let repoName: String?
    let branch: String?
    let isDirty: Bool
    let hosts: [MatrixTargetHostItem]
    let presets: [MatrixCommandPresetItem]

    enum CodingKeys: String, CodingKey {
        case selfHostId = "self_host_id"
        case repoName = "repo_name"
        case branch
        case isDirty = "is_dirty"
        case hosts
        case presets
    }
}

struct MatrixLegRequestPayload: Codable, Equatable, Sendable {
    let host: String?
    let os: String?
    let arch: String?
    let command: String?
    let prompt: String?
    let agentId: String?
    let artifactPaths: [String]
    let label: String?

    enum CodingKeys: String, CodingKey {
        case host
        case os
        case arch
        case command
        case prompt
        case agentId = "agent_id"
        case artifactPaths = "artifact_paths"
        case label
    }
}

struct MatrixRunRequestPayload: Codable, Equatable, Sendable {
    let cwd: String
    let legs: [MatrixLegRequestPayload]
    let includeWip: Bool
    let keepWorktree: Bool
    let timeoutSecs: Int?
    let sessionId: String?

    enum CodingKeys: String, CodingKey {
        case cwd
        case legs
        case includeWip = "include_wip"
        case keepWorktree = "keep_worktree"
        case timeoutSecs = "timeout_secs"
        case sessionId = "session_id"
    }
}

struct PulledMatrixArtifactItem: Codable, Equatable, Identifiable, Sendable {
    let relPath: String
    let localPath: String?
    let bytes: Int
    let sha256: String?
    let verified: Bool
    let error: String?

    var id: String { relPath }

    enum CodingKeys: String, CodingKey {
        case relPath = "rel_path"
        case localPath = "local_path"
        case bytes
        case sha256
        case verified
        case error
    }
}

struct MatrixLegResultItem: Codable, Equatable, Identifiable, Sendable {
    let legId: String
    let label: String
    let hostId: String
    let hostName: String
    let hostWebUrl: String
    let isSelf: Bool
    let os: String
    let arch: String
    let mode: String
    let command: String?
    let prompt: String?
    let status: String
    let exitCode: Int?
    let timedOut: Bool
    let durationMs: Int
    let stdoutTail: String
    let stderrTail: String
    let error: String?
    let worktreePath: String?
    let worktreeCleaned: Bool
    let branch: String?
    let bundleBytes: Int
    let artifacts: [PulledMatrixArtifactItem]
    let sessionId: String?
    let agentId: String?

    var id: String { legId }

    enum CodingKeys: String, CodingKey {
        case legId = "leg_id"
        case label
        case hostId = "host_id"
        case hostName = "host_name"
        case hostWebUrl = "host_web_url"
        case isSelf = "is_self"
        case os
        case arch
        case mode
        case command
        case prompt
        case status
        case exitCode = "exit_code"
        case timedOut = "timed_out"
        case durationMs = "duration_ms"
        case stdoutTail = "stdout_tail"
        case stderrTail = "stderr_tail"
        case error
        case worktreePath = "worktree_path"
        case worktreeCleaned = "worktree_cleaned"
        case branch
        case bundleBytes = "bundle_bytes"
        case artifacts
        case sessionId = "session_id"
        case agentId = "agent_id"
    }
}

struct MatrixRunSnapshotItem: Codable, Equatable, Identifiable, Sendable {
    let matrixId: String
    let repoName: String
    let branch: String
    let headSha: String
    let cwd: String
    let status: String
    let createdAt: Int64
    let finishedAt: Int64?
    let legs: [MatrixLegResultItem]

    var id: String { matrixId }

    var isRunning: Bool {
        status == "running" || legs.contains { ["queued", "teleporting", "running"].contains($0.status) }
    }

    enum CodingKeys: String, CodingKey {
        case matrixId = "matrix_id"
        case repoName = "repo_name"
        case branch
        case headSha = "head_sha"
        case cwd
        case status
        case createdAt = "created_at"
        case finishedAt = "finished_at"
        case legs
    }
}

struct MatrixRunsListResponse: Codable, Equatable, Sendable {
    let runs: [MatrixRunSnapshotItem]
}

// MARK: - Pending Fleet Ops Models

struct PendingHumanOpItem: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let kind: String
    let inputKind: String?
    let title: String
    let prompt: String
    let options: [String]
    let op: String?
    let target: String?
    let scope: String?
    let reason: String?
    let commandPreview: String?
    let hostName: String
    let createdAt: Int64
    let expiresAt: Int64

    enum CodingKeys: String, CodingKey {
        case id
        case kind
        case inputKind = "input_kind"
        case title
        case prompt
        case options
        case op
        case target
        case scope
        case reason
        case commandPreview = "command_preview"
        case hostName = "host_name"
        case createdAt = "created_at"
        case expiresAt = "expires_at"
    }
}

struct PendingHumanOpsResponse: Codable, Equatable, Sendable {
    let pending: [PendingHumanOpItem]
}

struct HumanOpRespondPayload: Codable, Equatable, Sendable {
    let approved: Bool
    let text: String?
    let selectedOption: String?

    enum CodingKeys: String, CodingKey {
        case approved
        case text
        case selectedOption = "selected_option"
    }
}

// MARK: - Smart Launch Recommender

struct SmartLaunchRecommendation: Equatable, Sendable {
    let hostId: String
    let hostName: String
    let agentId: String?
    let agentName: String?
    let suggestedCwd: String?
    let reason: String
}

enum SmartLaunchRecommender {
    /// Recommends the best online host and agent for starting a new session based on
    /// repository presence, active turn load, memory/CPU headroom, and preferred agent availability.
    static func recommend(
        hosts: [CoreLaunchHost],
        health: [CoreFleetHostHealth],
        preferredAgentId: String?,
        repoLocations: [CoreRepoHostLocation] = []
    ) -> SmartLaunchRecommendation? {
        let onlineHosts = hosts.filter(\.online)
        guard !onlineHosts.isEmpty else { return nil }

        let healthById = Dictionary(uniqueKeysWithValues: health.map { ($0.hostId, $0) })
        let repoByHost = Dictionary(
            repoLocations.map { ($0.hostId, $0) },
            uniquingKeysWith: { first, second in first.score >= second.score ? first : second }
        )

        var bestHost: CoreLaunchHost?
        var bestScore = Int.min
        var bestReasons: [String] = []
        var bestCwd: String?

        for host in onlineHosts {
            var score = 0
            var reasons: [String] = []
            let h = healthById[host.hostId]
            let repoLoc = repoByHost[host.hostId]

            if let repoLoc {
                score += 60 + Int(repoLoc.score)
                reasons.append("repo ready")
            }
            if let preferred = preferredAgentId, host.agents.contains(where: { $0.id == preferred }) {
                score += 35
            } else if !host.agents.isEmpty {
                score += 10
            }

            if let h {
                score -= Int(h.activeTurns) * 25
                if h.activeTurns == 0 {
                    reasons.append("idle")
                } else {
                    reasons.append("\(h.activeTurns) active turn\(h.activeTurns == 1 ? "" : "s")")
                }
                if let used = h.memUsedMb, let total = h.memTotalMb, total > 0 {
                    let freePct = max(0, min(100, Int(((Double(total - used) / Double(total)) * 100.0).rounded())))
                    score += freePct / 4
                    if freePct >= 40 {
                        reasons.append("\(freePct)% RAM free")
                    }
                }
                if let cpu = h.cpuUsagePct, cpu.isFinite {
                    score += max(0, Int((100.0 - cpu) / 5.0))
                }
                if let vramTotal = h.gpuMemTotalMb, vramTotal > 0 {
                    score += 12
                }
            } else if host.isSelf {
                score += 5
                reasons.append("local host")
            }

            if host.role.lowercased() == "sandbox" {
                score -= 50
            }

            if score > bestScore {
                bestScore = score
                bestHost = host
                bestReasons = reasons
                bestCwd = repoLoc?.path ?? host.defaultCwd
            }
        }

        guard let chosen = bestHost else { return nil }
        let chosenAgent = chosen.agents.first { $0.id == preferredAgentId }
            ?? chosen.agents.first(where: \.isDefault)
            ?? chosen.agents.first
        let reasonText = bestReasons.isEmpty ? "Online & ready" : bestReasons.prefix(3).joined(separator: " · ")

        return SmartLaunchRecommendation(
            hostId: chosen.hostId,
            hostName: chosen.hostName,
            agentId: chosenAgent?.id,
            agentName: chosenAgent?.name,
            suggestedCwd: bestCwd,
            reason: reasonText
        )
    }
}
