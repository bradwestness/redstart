import Foundation
import XCTest
@testable import Redstart

final class PushAndSpeakersTests: XCTestCase {
    func testDecodesEndpointsAndCastSpeakers() throws {
        let epJson = Data("""
        {
          "host_id": "host-1",
          "host_name": "bazzite",
          "has_enabled_endpoints": true,
          "endpoints": [
            {
              "id": "push-cast-1",
              "label": "Office Nest Mini",
              "kind": "cast",
              "url": "cast://192.168.1.42:8009",
              "has_auth_token": false,
              "events": ["permission", "turn_completed"],
              "enabled": true,
              "last_status": "ok"
            }
          ]
        }
        """.utf8)
        let decoded = try PushAndSpeakersParser.decodeEndpointsResponse(epJson)
        XCTAssertEqual(decoded.hostName, "bazzite")
        XCTAssertTrue(decoded.hasEnabledEndpoints)
        XCTAssertEqual(decoded.endpoints.count, 1)
        XCTAssertEqual(decoded.endpoints[0].kind, "cast")
        XCTAssertEqual(PushTransportKind.displayLabel(for: decoded.endpoints[0].kind), "Google Cast")

        let discJson = Data("""
        {
          "speakers": [
            {
              "id": "nest-1",
              "name": "Office Nest Mini",
              "model": "Google Nest Mini",
              "host": "192.168.1.42",
              "port": 8009,
              "url": "cast://192.168.1.42:8009"
            }
          ],
          "tts": {
            "neural_configured": true,
            "neural_host": "127.0.0.1:8880",
            "os_fallback": "espeak-ng",
            "ready": true
          },
          "saved_cast_count": 1
        }
        """.utf8)
        let disc = try PushAndSpeakersParser.decodeSpeakerDiscoverResponse(discJson)
        XCTAssertEqual(disc.speakers.count, 1)
        XCTAssertEqual(disc.speakers[0].url, "cast://192.168.1.42:8009")
        XCTAssertEqual(PushAndSpeakersParser.formatTtsSummary(disc.tts), "TTS: neural (127.0.0.1:8880)")
    }

    func testTransportKindHintsAndBearerVisibility() {
        XCTAssertFalse(PushTransportKind.cast.supportsBearerToken)
        XCTAssertTrue(PushTransportKind.cast.urlPlaceholder.hasPrefix("cast://"))
        XCTAssertTrue(PushTransportKind.ntfy.supportsBearerToken)
        XCTAssertTrue(PushTransportKind.webhook.supportsBearerToken)
    }

    func testClientAttachesTokenOnWssAndStripsTokenOnRemotePlaintextWs() async {
        final class CaptureBox: @unchecked Sendable {
            private let lock = NSLock()
            var authHeaders: [String?] = []
            var methods: [String] = []
            func record(_ req: URLRequest) {
                lock.lock()
                authHeaders.append(req.value(forHTTPHeaderField: "Authorization"))
                methods.append(req.httpMethod ?? "")
                lock.unlock()
            }
        }

        let box = CaptureBox()
        let client = PushAndSpeakersClient { req in
            box.record(req)
            let url = req.url ?? URL(string: "https://example.ts.net/api/speakers/discover")!
            let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil, headerFields: nil)!
            let body = Data("""
            {"speakers":[],"tts":{"neural_configured":false,"ready":true},"saved_cast_count":0}
            """.utf8)
            return (body, resp)
        }

        let wssRes = await client.discoverSpeakers(
            wsUrl: "wss://bazzite.tail.ts.net/acp",
            token: "secret-123"
        )
        XCTAssertNoThrow(try wssRes.get())
        XCTAssertEqual(box.authHeaders.first ?? nil, "Bearer secret-123")
        XCTAssertEqual(box.methods.first, "GET")

        // Remote plaintext ws:// must never leak the Bearer token.
        let wsRes = await client.discoverSpeakers(
            wsUrl: "ws://192.168.1.10:9123/acp",
            token: "secret-123"
        )
        XCTAssertNoThrow(try wsRes.get())
        XCTAssertEqual(box.authHeaders.count, 2)
        XCTAssertNil(box.authHeaders[1])
    }

    func testClientShortCircuitsOnUnauthorizedAndParsesServerError() async {
        let client = PushAndSpeakersClient { req in
            let url = req.url ?? URL(string: "https://bazzite.tail.ts.net/api/push/endpoints")!
            let resp = HTTPURLResponse(url: url, statusCode: 400, httpVersion: nil, headerFields: nil)!
            return (Data("{\"error\":\"cast:// URLs require endpoint kind cast\"}".utf8), resp)
        }
        let payload = PushUpsertPayload(
            id: nil,
            label: "Bad",
            kind: "ntfy",
            url: "cast://192.168.1.42:8009",
            authToken: nil,
            events: PushAndSpeakersParser.defaultPushEvents,
            enabled: true,
            deviceId: nil
        )
        let res = await client.upsertEndpoint(
            wsUrl: "wss://bazzite.tail.ts.net/acp",
            token: "tok",
            payload: payload
        )
        switch res {
        case .failure(let err):
            XCTAssertEqual(err, .serverError("cast:// URLs require endpoint kind cast"))
        case .success:
            XCTFail("Expected server error failure")
        }
    }
}
