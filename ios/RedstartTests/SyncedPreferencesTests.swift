import AVFoundation
import Foundation
import XCTest
@testable import Redstart

final class SyncedPreferencesTests: XCTestCase {
    func testApplyRemotePrefsParsesValidValuesAndIgnoresUnknownOnes() {
        var snap = SyncedPrefsSnapshot()
        SyncedPrefsCodec.applyRemotePrefs(
            [
                "theme": "dark",
                "busy_send_mode": "interrupt",
                "auto_archive_days": "14",
                "concise_mode": "true",
                "ptt_auto_send": "false",
                "voice_replies": "false",
                "tts_voice": "com.apple.voice.compact.en-US.Samantha",
                "tts_rate": "1.25",
            ],
            to: &snap
        )

        XCTAssertEqual(snap.theme, .dark)
        XCTAssertEqual(snap.busySendMode, .interrupt)
        XCTAssertEqual(snap.busySendMode.wireQueueMode, "steer")
        XCTAssertEqual(snap.autoArchiveDays, .fourteen)
        XCTAssertTrue(snap.conciseMode)
        XCTAssertFalse(snap.pttAutoSend)
        XCTAssertFalse(snap.spokenRepliesEnabled)
        XCTAssertEqual(snap.ttsVoiceIdentifier, "com.apple.voice.compact.en-US.Samantha")
        XCTAssertEqual(snap.ttsSpeechRate, 1.25, accuracy: 0.001)

        // Invalid values must not clobber existing state.
        SyncedPrefsCodec.applyRemotePrefs(
            [
                "theme": "neon",
                "busy_send_mode": "bogus",
                "auto_archive_days": "999",
                "tts_rate": "nan",
            ],
            to: &snap
        )
        XCTAssertEqual(snap.theme, .dark)
        XCTAssertEqual(snap.busySendMode, .interrupt)
        XCTAssertEqual(snap.autoArchiveDays, .fourteen)
        XCTAssertEqual(snap.ttsSpeechRate, 1.25, accuracy: 0.001)
    }

    func testSpeechRateClampingAndAvSpeechRateBounds() {
        XCTAssertEqual(SyncedPrefsCodec.clampSpeechRateMultiplier(0.2), 0.8, accuracy: 0.001)
        XCTAssertEqual(SyncedPrefsCodec.clampSpeechRateMultiplier(3.0), 1.5, accuracy: 0.001)
        XCTAssertEqual(SyncedPrefsCodec.clampSpeechRateMultiplier(.nan), 1.0, accuracy: 0.001)
        XCTAssertEqual(SyncedPrefsCodec.formatSpeechRateWireValue(1.15), "1.15")

        let low = SyncedPrefsCodec.avSpeechRate(for: 0.8)
        let mid = SyncedPrefsCodec.avSpeechRate(for: 1.0)
        let high = SyncedPrefsCodec.avSpeechRate(for: 1.5)
        XCTAssertGreaterThanOrEqual(low, AVSpeechUtteranceMinimumSpeechRate)
        XCTAssertLessThanOrEqual(high, AVSpeechUtteranceMaximumSpeechRate)
        XCTAssertLessThan(low, mid)
        XCTAssertLessThan(mid, high)
    }

    func testClientFetchesUpdatesAndSyncsFleetPrefs() async {
        final class RequestLog: @unchecked Sendable {
            private let lock = NSLock()
            var entries: [(method: String, path: String, auth: String?)] = []
            func add(_ req: URLRequest) {
                lock.lock()
                entries.append((
                    req.httpMethod ?? "",
                    req.url?.path ?? "",
                    req.value(forHTTPHeaderField: "Authorization")
                ))
                lock.unlock()
            }
        }

        let log = RequestLog()
        let client = SyncedPreferencesClient { req in
            log.add(req)
            let url = req.url ?? URL(string: "https://bazzite.tail.ts.net/api/fleet/prefs")!
            let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil, headerFields: nil)!
            if url.path.hasSuffix("/sync") {
                return (Data("{\"peers_synced\":2,\"peers_failed\":0}".utf8), resp)
            }
            return (
                Data("{\"prefs\":{\"busy_send_mode\":\"interrupt\",\"auto_archive_days\":\"7\"},\"has_multiple_hosts\":true}".utf8),
                resp
            )
        }

        let fetched = await client.fetchPrefs(wsUrl: "wss://bazzite.tail.ts.net/acp", token: "tok-1")
        switch fetched {
        case .success(let payload):
            XCTAssertEqual(payload.prefs["busy_send_mode"], "interrupt")
            XCTAssertEqual(payload.hasMultipleHosts, true)
        case .failure(let err):
            XCTFail("Unexpected error: \(err)")
        }

        let updated = await client.updatePrefs(
            wsUrl: "wss://bazzite.tail.ts.net/acp",
            token: "tok-1",
            prefs: ["concise_mode": "true"]
        )
        XCTAssertNoThrow(try updated.get())

        let synced = await client.syncFleetSettings(wsUrl: "wss://bazzite.tail.ts.net/acp", token: "tok-1")
        switch synced {
        case .success(let s):
            XCTAssertEqual(SyncedPrefsCodec.formatSyncSummary(s), "Synced settings with 2 peer host(s).")
        case .failure(let err):
            XCTFail("Unexpected error: \(err)")
        }

        XCTAssertEqual(log.entries.count, 3)
        XCTAssertEqual(log.entries[0].auth, "Bearer tok-1")
        XCTAssertEqual(log.entries[1].method, "POST")
        XCTAssertTrue(log.entries[2].path.hasSuffix("/api/fleet/sync"))
    }
}
