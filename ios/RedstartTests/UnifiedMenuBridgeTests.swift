import RedstartCore
import XCTest

final class UnifiedMenuBridgeTests: XCTestCase {
    func testUnifiedMenuFilteringAndFormattingViaRedstartCore() {
        let sessions = [
            CoreUnifiedMenuSessionInput(
                hostId: "h-self",
                hostName: "bazzite",
                isSelf: true,
                agentId: "agy",
                agentLabel: "Antigravity",
                sessionId: "s-live",
                title: "Build iOS MVP",
                cwd: "/home/brad/source/repos/redstart",
                updatedAt: 1_796_600_200,
                pinned: false,
                archived: false,
                hasActiveTurn: true,
                liveState: "live_redstart"
            ),
            CoreUnifiedMenuSessionInput(
                hostId: "h-mac",
                hostName: "macbook",
                isSelf: false,
                agentId: "codex",
                agentLabel: "Codex",
                sessionId: "s-pinned",
                title: nil,
                cwd: "/Users/brad/source/repos/redstart",
                updatedAt: 1_796_600_100,
                pinned: true,
                archived: false,
                hasActiveTurn: false,
                liveState: nil
            ),
        ]

        let pinnedFilter = CoreUnifiedFilterState(
            tab: .pinned,
            hostId: nil,
            agentId: nil,
            includeArchived: false,
            activeSessionId: nil,
            activeAgentId: nil,
            recentLimit: 5
        )
        let pinnedIndices = coreFilterAndSortUnifiedSessions(
            sessions: sessions,
            filters: pinnedFilter,
            query: "",
            searchSnippetSessionIds: []
        )
        XCTAssertEqual(pinnedIndices, [1])

        let formattedTitle = coreUnifiedFormatDisplayTitle(
            title: nil,
            cwd: "/Users/brad/source/repos/redstart",
            sessionId: "3ab8c54b-d008-48d4-8867-111122223333"
        )
        XCTAssertTrue(formattedTitle.contains("redstart"))

        let meta = coreUnifiedFormatRowMetaLine(
            agentLabel: "Codex",
            hostName: "macbook",
            cwd: "/Users/brad/source/repos/redstart",
            updatedAt: 1_796_600_100,
            nowMs: 1_796_600_160_000,
            showHostTag: true,
            showAgentTag: true
        )
        XCTAssertTrue(meta.contains("Codex"))
        XCTAssertTrue(meta.contains("macbook"))
    }
}
