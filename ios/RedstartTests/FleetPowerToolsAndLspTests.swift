import Foundation
import RedstartCore
import XCTest

@testable import Redstart

final class FleetPowerToolsAndLspTests: XCTestCase {
    func testFleetPowerToolsClientTeleportMatrixAndOps() async {
        let client = FleetPowerToolsClient { req in
            let url = req.url?.absoluteString ?? ""
            let resp = HTTPURLResponse(
                url: req.url!,
                statusCode: 200,
                httpVersion: nil,
                headerFields: nil
            )!

            if url.contains("/api/fleet/teleport") {
                XCTAssertEqual(req.httpMethod, "POST")
                XCTAssertEqual(req.value(forHTTPHeaderField: "Authorization"), "Bearer tok-123")
                let json = """
                {
                  "host_id": "mac-mini",
                  "host_name": "mac-mini",
                  "host_web_url": "https://mac.ts.net",
                  "is_self": false,
                  "dest_repo_path": "/Users/brad/redstart",
                  "worktree_path": "/Users/brad/redstart/.redstart-worktrees/teleport-1",
                  "branch": "teleport/feat-1",
                  "head_sha": "0123456789abcdef0123456789abcdef01234567",
                  "wip_applied": true,
                  "imported_checkpoints": 2,
                  "bundle_bytes": 40960,
                  "files_changed_summary": "3 files changed"
                }
                """
                return (Data(json.utf8), resp)
            }

            if url.contains("/api/fleet/matrix/targets") {
                let json = """
                {
                  "self_host_id": "bazzite",
                  "repo_name": "redstart",
                  "branch": "main",
                  "is_dirty": true,
                  "hosts": [
                    {
                      "host_id": "bazzite",
                      "host_name": "bazzite",
                      "host_web_url": "https://bazzite.ts.net",
                      "is_self": true,
                      "online": true,
                      "os": "linux",
                      "arch": "x86_64",
                      "has_repo": true,
                      "agents": ["agy", "claude"]
                    },
                    {
                      "host_id": "mac-mini",
                      "host_name": "mac-mini",
                      "host_web_url": "https://mac.ts.net",
                      "is_self": false,
                      "online": true,
                      "os": "macos",
                      "arch": "aarch64",
                      "has_repo": true,
                      "agents": ["claude"]
                    }
                  ],
                  "presets": [
                    { "label": "cargo test", "command": "cargo test" }
                  ]
                }
                """
                return (Data(json.utf8), resp)
            }

            if url.contains("/api/fleet/ops/pending") {
                let json = """
                {
                  "pending": [
                    {
                      "id": "op-1234",
                      "kind": "homelab_op",
                      "input_kind": "confirm",
                      "title": "Restart Service",
                      "prompt": "Restart caddy.service on homelab?",
                      "options": ["Approve", "Deny"],
                      "host_name": "bazzite",
                      "created_at": 1700000000,
                      "expires_at": 1700000120
                    }
                  ]
                }
                """
                return (Data(json.utf8), resp)
            }

            if url.contains("/api/fleet/ops/op-1234/respond") {
                XCTAssertEqual(req.httpMethod, "POST")
                return (Data(#"{"ok":true,"id":"op-1234"}"#.utf8), resp)
            }

            return (Data("{}".utf8), resp)
        }

        let wsUrl = "wss://bazzite.ts.net/acp"
        let teleport = await client.teleportWorktree(
            wsUrl: wsUrl,
            token: "tok-123",
            request: FleetTeleportRequestPayload(
                targetHostId: "mac-mini",
                cwd: "/repo/redstart",
                sessionId: nil,
                sourceAgentId: "agy",
                targetAgentId: nil,
                destRepoPath: nil,
                includeWip: true,
                includeCheckpoints: true,
                handoffSession: true,
                branchHint: "feat-1"
            )
        )
        if case .success(let res) = teleport {
            XCTAssertEqual(res.hostName, "mac-mini")
            XCTAssertEqual(res.branch, "teleport/feat-1")
            XCTAssertEqual(res.bundleBytes, 40960)
            XCTAssertTrue(res.wipApplied)
        } else {
            XCTFail("Expected teleport success, got \(teleport)")
        }

        let targets = await client.fetchMatrixTargets(wsUrl: wsUrl, token: "tok-123", cwd: "/repo/redstart")
        if case .success(let payload) = targets {
            XCTAssertEqual(payload.hosts.count, 2)
            XCTAssertEqual(payload.presets.first?.command, "cargo test")
        } else {
            XCTFail("Expected matrix targets success, got \(targets)")
        }

        let ops = await client.listPendingOps(wsUrl: wsUrl, token: "tok-123")
        if case .success(let items) = ops {
            XCTAssertEqual(items.count, 1)
            XCTAssertEqual(items.first?.id, "op-1234")
        } else {
            XCTFail("Expected pending ops success, got \(ops)")
        }

        let respond = await client.respondToPendingOp(
            wsUrl: wsUrl,
            token: "tok-123",
            id: "op-1234",
            payload: HumanOpRespondPayload(approved: true, text: nil, selectedOption: "Approve")
        )
        switch respond {
        case .success: break
        case .failure(let err): XCTFail("Expected respond success, got \(err)")
        }
    }

    func testSmartLaunchRecommenderPrefersOnlineIdleHostWithPreferredAgent() {
        let hostA = CoreLaunchHost(
            hostId: "busy-box",
            hostName: "busy-box",
            isSelf: true,
            role: "host",
            online: true,
            canWake: false,
            webUrl: "https://busy.ts.net",
            wsUrl: "wss://busy.ts.net/acp",
            defaultCwd: "/repo",
            agents: [
                CoreLaunchAgent(id: "agy", name: "Antigravity", running: true, isDefault: true, remoteHostId: nil, remoteHostName: nil, remoteAgentId: nil),
            ]
        )
        let hostB = CoreLaunchHost(
            hostId: "idle-mac",
            hostName: "idle-mac",
            isSelf: false,
            role: "host",
            online: true,
            canWake: false,
            webUrl: "https://mac.ts.net",
            wsUrl: "wss://mac.ts.net/acp",
            defaultCwd: "/Users/brad/repo",
            agents: [
                CoreLaunchAgent(id: "claude", name: "Claude Code", running: true, isDefault: true, remoteHostId: nil, remoteHostName: nil, remoteAgentId: nil),
            ]
        )
        let healthA = CoreFleetHostHealth(
            peerId: "self", hostId: "busy-box", hostName: "busy-box",
            webUrl: "https://busy.ts.net", wsUrl: "wss://busy.ts.net/acp",
            isSelf: true, online: true, latencyMs: 1, serverVersion: "0.12.1",
            latestVersion: nil, updateAvailable: false, canSelfUpdate: false,
            hostOs: "linux", cpuUsagePct: 88.0, memUsedMb: 58000, memTotalMb: 64000,
            gpuName: nil, gpuMemUsedMb: nil, gpuMemTotalMb: nil, activeTurns: 4,
            installedAgents: ["agy"], runningAgents: ["agy"], canWake: false,
            macAddress: nil, error: nil
        )
        let healthB = CoreFleetHostHealth(
            peerId: "peer-1", hostId: "idle-mac", hostName: "idle-mac",
            webUrl: "https://mac.ts.net", wsUrl: "wss://mac.ts.net/acp",
            isSelf: false, online: true, latencyMs: 12, serverVersion: "0.12.1",
            latestVersion: nil, updateAvailable: false, canSelfUpdate: false,
            hostOs: "macos", cpuUsagePct: 12.0, memUsedMb: 6000, memTotalMb: 32000,
            gpuName: nil, gpuMemUsedMb: nil, gpuMemTotalMb: nil, activeTurns: 0,
            installedAgents: ["claude"], runningAgents: ["claude"], canWake: false,
            macAddress: nil, error: nil
        )

        let rec = SmartLaunchRecommender.recommend(
            hosts: [hostA, hostB],
            health: [healthA, healthB],
            preferredAgentId: "claude"
        )
        XCTAssertEqual(rec?.hostId, "idle-mac")
        XCTAssertEqual(rec?.agentId, "claude")
    }

    func testLspDiagnosticsClientAndFiltering() async {
        let client = LspDiagnosticsClient { req in
            let url = req.url?.absoluteString ?? ""
            let resp = HTTPURLResponse(url: req.url!, statusCode: 200, httpVersion: nil, headerFields: nil)!
            if url.contains("/api/workspace/lsp/status") {
                let json = """
                {
                  "detected_language": "rust",
                  "available_server": "rust-analyzer",
                  "active_servers": [
                    { "language": "rust", "server_name": "rust-analyzer", "alive": true, "idle_secs": 4 }
                  ]
                }
                """
                return (Data(json.utf8), resp)
            }
            let json = """
            {
              "language": "rust",
              "server_name": "rust-analyzer",
              "available": true,
              "total_errors": 1,
              "total_warnings": 1,
              "truncated": false,
              "files": [
                { "path": "src/main.rs", "errors": 1, "warnings": 1, "infos": 0, "hints": 0 }
              ],
              "items": [
                { "path": "src/main.rs", "line": 12, "col": 5, "severity": "error", "code": "E0308", "source": "rustc", "message": "mismatched types" },
                { "path": "src/main.rs", "line": 20, "col": 1, "severity": "warning", "message": "unused variable" }
              ]
            }
            """
            return (Data(json.utf8), resp)
        }

        let status = await client.fetchStatus(wsUrl: "wss://host.ts.net/acp", token: "t", cwd: "/repo")
        if case .success(let st) = status {
            XCTAssertEqual(st.availableServer, "rust-analyzer")
        } else {
            XCTFail("Expected LSP status success")
        }

        let diag = await client.fetchDiagnostics(wsUrl: "wss://host.ts.net/acp", token: "t", cwd: "/repo")
        if case .success(let snap) = diag {
            XCTAssertEqual(snap.totalErrors, 1)
            XCTAssertEqual(LspDiagnosticsHelper.filter(items: snap.items, severityFilter: .error).count, 1)
            XCTAssertEqual(LspDiagnosticsHelper.diagnostics(forFile: "src/main.rs", in: snap).count, 2)
            XCTAssertEqual(LspDiagnosticsHelper.summaryBadge(errors: 1, warnings: 2), "1 err · 2 warn")
        } else {
            XCTFail("Expected LSP diagnostics success")
        }
    }

    func testAudioClipEncodingAndPttRawAudioSyncedPref() {
        let raw = Data(repeating: 0x42, count: 512)
        let encoded = AudioClipEncoder.encodeBoundedAudioData(raw, durationSeconds: 3.4)
        switch encoded {
        case .success(let att):
            let split = AttachmentEncoder.splitForPrompt([att])
            XCTAssertEqual(split.audio.count, 1)
            XCTAssertEqual(split.audio.first?.mimeType, "audio/mp4")
            XCTAssertTrue(split.images.isEmpty)
            XCTAssertTrue(split.resources.isEmpty)
        case .failure(let err):
            XCTFail("Expected audio clip encoding success, got \(err)")
        }

        let empty = AudioClipEncoder.encodeBoundedAudioData(Data(), durationSeconds: 1.0)
        if case .failure = empty {} else { XCTFail("Expected empty audio failure") }

        var prefs = SyncedPrefsSnapshot()
        SyncedPrefsCodec.applyRemotePrefs(["ptt_raw_audio": "true"], to: &prefs)
        XCTAssertTrue(prefs.pttRawAudio)
        XCTAssertEqual(AudioClipEncoder.formatDuration(65), "1:05")
    }
}
