import RedstartCore
import XCTest
@testable import Redstart

final class UnifiedHostListTests: XCTestCase {
    private func makeHealth(
        peerId: String,
        hostId: String,
        hostName: String,
        wsUrl: String,
        isSelf: Bool = false,
        online: Bool = true,
        activeTurns: Int32 = 0
    ) -> CoreFleetHostHealth {
        CoreFleetHostHealth(
            peerId: peerId,
            hostId: hostId,
            hostName: hostName,
            webUrl: wsUrl.replacingOccurrences(of: "wss://", with: "https://"),
            wsUrl: wsUrl,
            isSelf: isSelf,
            online: online,
            latencyMs: isSelf ? nil : 12,
            serverVersion: "0.12.1",
            latestVersion: nil,
            updateAvailable: false,
            canSelfUpdate: true,
            hostOs: "linux",
            cpuUsagePct: 12.0,
            memUsedMb: 4096,
            memTotalMb: 16384,
            gpuName: nil,
            gpuMemUsedMb: nil,
            gpuMemTotalMb: nil,
            activeTurns: activeTurns,
            installedAgents: ["agy"],
            runningAgents: ["agy"],
            canWake: false,
            macAddress: nil,
            error: nil
        )
    }

    func testMergeCombinesFleetHealthAndLocallyPairedHostsWithEditAndForgetActions() {
        let bazziteSaved = SavedHostProfile(
            id: "saved-bazzite",
            serverHostId: "srv-bazzite",
            name: "bazzite",
            baseUrl: "wss://bazzite.tailc8ba29.ts.net/acp"
        )
        let demoSaved = SavedHostProfile(
            id: "saved-demo",
            serverHostId: "srv-demo",
            name: "redstart-demo",
            baseUrl: "wss://bazzite.tailc8ba29.ts.net:10000/acp"
        )

        let healthHosts = [
            makeHealth(
                peerId: "self",
                hostId: "srv-bazzite",
                hostName: "bazzite",
                wsUrl: "wss://bazzite.tailc8ba29.ts.net/acp",
                isSelf: true,
                online: true,
                activeTurns: 1
            ),
            makeHealth(
                peerId: "mesh-mac",
                hostId: "srv-mac",
                hostName: "ML-J1QVPM2FW9",
                wsUrl: "wss://ml-j1qvpm2fw9.tailc8ba29.ts.net/acp",
                isSelf: false,
                online: true
            ),
        ]

        let merged = UnifiedHostListBuilder.merge(
            healthHosts: healthHosts,
            savedHosts: [bazziteSaved, demoSaved],
            activeHostId: bazziteSaved.id
        )

        XCTAssertEqual(merged.count, 3)

        // Active host comes first with saved profile attached for Edit/Remove.
        XCTAssertEqual(merged[0].name, "bazzite")
        XCTAssertTrue(merged[0].isActive)
        XCTAssertFalse(merged[0].canSwitch)
        XCTAssertTrue(merged[0].canEdit)
        XCTAssertEqual(merged[0].savedProfile?.id, bazziteSaved.id)

        // Online mesh peer without a saved profile can switch cleanly.
        XCTAssertEqual(merged[1].name, "ML-J1QVPM2FW9")
        XCTAssertFalse(merged[1].isActive)
        XCTAssertTrue(merged[1].canSwitch)
        XCTAssertFalse(merged[1].canEdit)
        XCTAssertFalse(merged[1].canForget)

        // Locally paired non-mesh host appears with Switch, Edit, and Remove/Forget enabled.
        XCTAssertEqual(merged[2].name, "redstart-demo")
        XCTAssertFalse(merged[2].isActive)
        XCTAssertTrue(merged[2].canSwitch)
        XCTAssertTrue(merged[2].canEdit)
        XCTAssertTrue(merged[2].canForget)
        XCTAssertEqual(merged[2].savedProfile?.id, demoSaved.id)
    }

    func testMergeShowsSavedHostsWhenDisconnected() {
        let demoSaved = SavedHostProfile(
            id: "saved-demo",
            name: "redstart-demo",
            baseUrl: "wss://bazzite.tailc8ba29.ts.net:10000/acp"
        )
        let merged = UnifiedHostListBuilder.merge(
            healthHosts: [],
            savedHosts: [demoSaved],
            activeHostId: demoSaved.id
        )
        XCTAssertEqual(merged.count, 1)
        XCTAssertTrue(merged[0].isActive)
        XCTAssertTrue(merged[0].canEdit)
        XCTAssertTrue(merged[0].canForget)
    }
}
