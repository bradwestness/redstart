import Foundation
import XCTest
@testable import Redstart

final class McpHubAndTelemetryTests: XCTestCase {
    func testDecodesMcpHubServersAndFormatsStatusLabels() throws {
        let json = Data("""
        {
          "servers": [
            {
              "id": "linear",
              "name": "Linear",
              "transport": "http",
              "endpoint_url": "https://mcp.linear.app/mcp",
              "auth_mode": "oauth2",
              "has_tokens": false,
              "has_bearer_token": false,
              "status": "needs_auth",
              "needs_reconnect": true,
              "attach_default": true,
              "share_with_fleet": false,
              "enabled": true,
              "proxy_path": "/mcp-proxy/linear"
            }
          ],
          "host_name": "bazzite",
          "has_mesh_peers": true
        }
        """.utf8)
        let decoded = try JSONDecoder().decode(McpHubListResponse.self, from: json)
        XCTAssertEqual(decoded.servers.count, 1)
        XCTAssertEqual(decoded.servers[0].id, "linear")
        XCTAssertEqual(TelemetryFormatter.statusLabel(for: decoded.servers[0]), "Needs Auth")
        XCTAssertEqual(decoded.hasMeshPeers, true)
    }

    func testDecodesTurnTelemetryAndFormatsMetrics() throws {
        let json = Data("""
        {
          "session_id": "s-1",
          "turns": [
            {
              "id": 7,
              "session_id": "s-1",
              "turn_index": 3,
              "agent_id": "agy",
              "model_id": "gemini-3-pro",
              "stop_reason": "end_turn",
              "started_at_ms": 1000,
              "completed_at_ms": 6200,
              "ttft_ms": 480,
              "duration_ms": 5200,
              "thinking_ms": 1200,
              "streaming_ms": 2800,
              "tool_ms": 1200,
              "tool_count": 2,
              "input_tokens": 12000,
              "output_tokens": 410,
              "thought_tokens": 90,
              "cached_read_tokens": 8000,
              "cost_amount": 0.0085,
              "cost_currency": "USD",
              "is_estimated": false,
              "active_tps_x10": 825,
              "e2e_tps_x10": 640,
              "sparkline_tps_x10": [300, 750, 900, 620]
            }
          ]
        }
        """.utf8)
        let decoded = try JSONDecoder().decode(SessionTelemetryResponse.self, from: json)
        XCTAssertEqual(decoded.turns.count, 1)
        let turn = decoded.turns[0]
        XCTAssertEqual(TelemetryFormatter.formatDurationMs(turn.durationMs), "5.2s")
        XCTAssertEqual(TelemetryFormatter.formatDurationMs(turn.ttftMs ?? 0), "480ms")
        XCTAssertEqual(TelemetryFormatter.formatTpsX10(turn.activeTpsX10), "82.5 tok/s")
        XCTAssertEqual(TelemetryFormatter.formatCost(amount: turn.costAmount, currency: turn.costCurrency), "$0.0085")
        let fracs = TelemetryFormatter.phaseFractions(for: turn)
        XCTAssertEqual(fracs.thinking + fracs.streaming + fracs.tool, 1.0, accuracy: 0.001)
    }

    func testClientFetchesMcpServersAndTelemetryWithAuth() async {
        let client = McpHubAndTelemetryClient { req in
            let url = req.url ?? URL(string: "https://bazzite.tail.ts.net/api/mcp-hub/servers")!
            let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil, headerFields: nil)!
            if url.path.contains("/telemetry") {
                return (Data("{\"session_id\":\"s-1\",\"turns\":[]}".utf8), resp)
            }
            if url.path.contains("/oauth/start") {
                return (Data("{\"authorize_url\":\"https://auth.example.com/authorize\"}".utf8), resp)
            }
            return (Data("{\"servers\":[],\"host_name\":\"bazzite\",\"has_mesh_peers\":false}".utf8), resp)
        }

        let servers = await client.listMcpServers(wsUrl: "wss://bazzite.tail.ts.net/acp", token: "tok")
        XCTAssertNoThrow(try servers.get())

        let oauth = await client.startOAuthFlow(wsUrl: "wss://bazzite.tail.ts.net/acp", token: "tok", id: "linear")
        switch oauth {
        case .success(let url):
            XCTAssertEqual(url.absoluteString, "https://auth.example.com/authorize")
        case .failure(let err):
            XCTFail("Unexpected OAuth failure: \(err)")
        }

        let telemetry = await client.fetchSessionTelemetry(
            wsUrl: "wss://bazzite.tail.ts.net/acp",
            token: "tok",
            sessionId: "s-1"
        )
        switch telemetry {
        case .success(let turns):
            XCTAssertEqual(turns.count, 0)
        case .failure(let err):
            XCTFail("Unexpected telemetry failure: \(err)")
        }
    }
}
