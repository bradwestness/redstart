import Foundation
import RedstartCore
import SwiftUI
import XCTest
@testable import Redstart

final class PanelsAndSchedulesTests: XCTestCase {
    func testPanelStyleSortingRefreshIntervalAndIconMapping() {
        let p1 = CoreSessionPanel(
            sessionId: "s1",
            panelId: "b",
            title: "Second",
            subtitle: nil,
            icon: "chart",
            placement: "side",
            sortOrder: 20,
            revision: 1,
            updatedAt: 100,
            liveSource: "host_stats",
            liveRefreshSecs: 1,
            blocks: [],
            liveBlocks: [],
            liveError: nil
        )
        let p2 = CoreSessionPanel(
            sessionId: "s1",
            panelId: "a",
            title: "First",
            subtitle: "Live",
            icon: "checklist",
            placement: "side",
            sortOrder: 5,
            revision: 2,
            updatedAt: 200,
            liveSource: nil,
            liveRefreshSecs: 15,
            blocks: [],
            liveBlocks: [],
            liveError: nil
        )

        let sorted = PanelStyleHelpers.sortedPanels([p1, p2])
        XCTAssertEqual(sorted.map(\.panelId), ["a", "b"])
        // Minimum refresh interval is clamped to >= 5s (matching MIN_LIVE_REFRESH_SECS).
        XCTAssertEqual(PanelStyleHelpers.minimumRefreshIntervalSeconds(for: [p1, p2]), 5)
        XCTAssertNil(PanelStyleHelpers.minimumRefreshIntervalSeconds(for: []))
        XCTAssertEqual(PanelStyleHelpers.sfSymbol(for: "chart"), "chart.bar.fill")
        XCTAssertEqual(PanelStyleHelpers.sfSymbol(for: "unknown-slug"), "rectangle.3.group")
    }

    func testPanelActionFeedbackHandlesEnqueuedSuggestTerminalAndErrors() {
        let enqueued = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: true,
            mode: "enqueued",
            panelId: "p1",
            revision: 3,
            prompt: "[Panel Build] Run deploy",
            command: nil,
            error: nil
        ))
        XCTAssertTrue(enqueued.ok)
        XCTAssertEqual(enqueued.message, "Sent panel action to agent.")
        XCTAssertNil(enqueued.suggestedPrompt)
        XCTAssertNil(enqueued.suggestedCommand)

        let cmdOutcome = CorePanelActionOutcome(
            ok: true,
            mode: "suggest_terminal",
            panelId: "p1",
            revision: 3,
            prompt: nil,
            command: "cargo test --workspace",
            error: nil
        )
        let fb = PanelActionFeedback.from(outcome: cmdOutcome)
        XCTAssertTrue(fb.ok)
        XCTAssertEqual(fb.suggestedCommand, "cargo test --workspace")
        XCTAssertNil(fb.suggestedPrompt)

        let unsafeCmdOutcome = CorePanelActionOutcome(
            ok: true,
            mode: "suggest_terminal",
            panelId: "p1",
            revision: 3,
            prompt: nil,
            command: "echo hi\nrm -rf /",
            error: nil
        )
        let unsafeFb = PanelActionFeedback.from(outcome: unsafeCmdOutcome)
        XCTAssertFalse(unsafeFb.ok)
        XCTAssertEqual(unsafeFb.message, PanelActionFeedback.unsafeCommandMessage)
        XCTAssertNil(unsafeFb.suggestedCommand)

        let trailingNewlineFb = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: true,
            mode: "suggest_command",
            panelId: "p1",
            revision: 3,
            prompt: nil,
            command: "cargo test\n",
            error: nil
        ))
        XCTAssertFalse(trailingNewlineFb.ok)
        XCTAssertNil(trailingNewlineFb.suggestedCommand)

        let bidiFb = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: true,
            mode: "suggest_terminal",
            panelId: "p1",
            revision: 3,
            prompt: nil,
            command: "echo \u{202E}evil",
            error: nil
        ))
        XCTAssertFalse(bidiFb.ok)
        XCTAssertNil(bidiFb.suggestedCommand)

        let defaultCtrlOnlyFb = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: true,
            mode: "custom",
            panelId: "p1",
            revision: 3,
            prompt: "Fallback prompt",
            command: "\u{1B}",
            error: nil
        ))
        XCTAssertFalse(defaultCtrlOnlyFb.ok)
        XCTAssertEqual(defaultCtrlOnlyFb.message, PanelActionFeedback.unsafeCommandMessage)
        XCTAssertNil(defaultCtrlOnlyFb.suggestedCommand)
        XCTAssertNil(defaultCtrlOnlyFb.suggestedPrompt)

        let enqueuedUnsafeCmdFb = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: true,
            mode: "enqueued",
            panelId: "p1",
            revision: 3,
            prompt: nil,
            command: "echo hi\nrm -rf /",
            error: nil
        ))
        XCTAssertTrue(enqueuedUnsafeCmdFb.ok)
        XCTAssertNil(enqueuedUnsafeCmdFb.suggestedCommand)

        let updatedUnsafeCmdFb = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: true,
            mode: "updated",
            panelId: "p1",
            revision: 3,
            prompt: nil,
            command: "echo \u{1B}[31mred",
            error: nil
        ))
        XCTAssertTrue(updatedUnsafeCmdFb.ok)
        XCTAssertNil(updatedUnsafeCmdFb.suggestedCommand)

        let spacedSafeCmdFb = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: true,
            mode: "suggest_terminal",
            panelId: "p1",
            revision: 3,
            prompt: nil,
            command: "  cargo test --workspace  ",
            error: nil
        ))
        XCTAssertTrue(spacedSafeCmdFb.ok)
        XCTAssertEqual(spacedSafeCmdFb.suggestedCommand, "cargo test --workspace")

        let draftFb = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: true,
            mode: "draft",
            panelId: "p1",
            revision: 3,
            prompt: "Review build logs",
            command: nil,
            error: nil
        ))
        XCTAssertTrue(draftFb.ok)
        XCTAssertEqual(draftFb.suggestedPrompt, "Review build logs")

        let failed = PanelActionFeedback.from(outcome: CorePanelActionOutcome(
            ok: false,
            mode: "error",
            panelId: "p1",
            revision: nil,
            prompt: nil,
            command: nil,
            error: "Revision conflict"
        ))
        XCTAssertFalse(failed.ok)
        XCTAssertEqual(failed.message, "Revision conflict")
    }

    func testPanelMutationFenceAndPendingConfirmValidation() {
        var fence = PanelMutationFence()
        guard let t1 = fence.begin() else {
            return XCTFail("Expected first panel mutation token")
        }
        XCTAssertTrue(fence.isMutating)
        XCTAssertTrue(fence.isActive(token: t1))
        XCTAssertNil(fence.begin())
        fence.reset()
        XCTAssertFalse(fence.isMutating)
        XCTAssertFalse(fence.isActive(token: t1))
        XCTAssertFalse(fence.finish(token: t1))

        let action = CorePanelAction(
            id: "deploy",
            label: "Deploy",
            kind: "button",
            tone: "warn",
            placeholder: nil,
            defaultValue: nil,
            submitLabel: nil,
            confirmPrompt: "Deploy to prod?",
            suggestCommand: nil,
            options: []
        )
        let panel = CoreSessionPanel(
            sessionId: "s-1",
            panelId: "ops",
            title: "Ops",
            subtitle: nil,
            icon: "activity",
            placement: "side",
            sortOrder: 0,
            revision: 1,
            updatedAt: 100,
            liveSource: nil,
            liveRefreshSecs: nil,
            blocks: [.actions(title: "Controls", items: [action])],
            liveBlocks: [],
            liveError: nil
        )
        let ctxA = PanelSessionContext(epoch: 1, hostId: "h1", sessionId: "s-1", cwd: "/repo")
        let ctxB = PanelSessionContext(epoch: 1, hostId: "h1", sessionId: "s-2", cwd: "/repo")
        let pendingAction = PendingPanelAction(panelId: "ops", action: action, value: nil, context: ctxA)
        let pendingDismiss = PendingPanelDismiss(panel: panel, context: ctxA)

        XCTAssertTrue(pendingAction.isValid(in: [panel], currentContext: ctxA))
        XCTAssertFalse(pendingAction.isValid(in: [panel], currentContext: ctxB))
        XCTAssertFalse(pendingAction.isValid(in: [], currentContext: ctxA))
        XCTAssertTrue(pendingDismiss.isValid(in: [panel], currentContext: ctxA))
        XCTAssertFalse(pendingDismiss.isValid(in: [panel], currentContext: ctxB))
        XCTAssertFalse(pendingDismiss.isValid(in: [], currentContext: ctxA))
    }

    func testLocalPanelDismissInvalidatesInFlightLoadFenceAndPreventsResurrection() {
        let panelA = CoreSessionPanel(
            sessionId: "s-1",
            panelId: "a",
            title: "Alpha",
            subtitle: nil,
            icon: "activity",
            placement: "side",
            sortOrder: 0,
            revision: 1,
            updatedAt: 100,
            liveSource: "host_stats",
            liveRefreshSecs: 10,
            blocks: [],
            liveBlocks: [],
            liveError: nil
        )
        let panelB = CoreSessionPanel(
            sessionId: "s-1",
            panelId: "b",
            title: "Beta",
            subtitle: nil,
            icon: "chart",
            placement: "side",
            sortOrder: 1,
            revision: 1,
            updatedAt: 100,
            liveSource: "host_stats",
            liveRefreshSecs: 10,
            blocks: [],
            liveBlocks: [],
            liveError: nil
        )

        var panels = [panelA, panelB]
        var loadFence = SheetLoadFence(isLoading: false)
        var loadFailed = true

        let inFlightSeq = loadFence.beginLoad()
        XCTAssertTrue(loadFence.isLoading)

        PanelStyleHelpers.applyLocalDismiss(
            panelId: "a",
            panels: &panels,
            loadFence: &loadFence,
            loadFailed: &loadFailed
        )

        XCTAssertEqual(panels.map(\.panelId), ["b"])
        XCTAssertFalse(loadFence.isLoading)
        XCTAssertFalse(loadFailed)
        // A pre-dismiss load completing afterward must be rejected so panel "a" cannot resurrect.
        XCTAssertFalse(loadFence.finishIfCurrent(seq: inFlightSeq))

        let postDismissSeq = loadFence.beginLoad()
        XCTAssertTrue(loadFence.finishIfCurrent(seq: postDismissSeq))
        XCTAssertFalse(loadFence.isLoading)
    }

    func testCoreSessionPanelsJsonParserRoundTrip() {
        let json = """
        {
          "session_id": "s-1",
          "count": 1,
          "panels": [
            {
              "session_id": "s-1",
              "panel_id": "build-status",
              "title": "Build Status",
              "subtitle": "CI",
              "icon": "activity",
              "placement": "side",
              "sort_order": 1,
              "revision": 4,
              "updated_at": 1700000000,
              "blocks": [
                {
                  "type": "metrics",
                  "title": "KPIs",
                  "items": [
                    { "label": "Pass Rate", "value": "100%", "delta": "+2%", "tone": "ok", "sparkline": [98.0, 100.0] }
                  ]
                },
                {
                  "type": "checklist",
                  "id": "cl-1",
                  "title": "Release Steps",
                  "notify_on_toggle": true,
                  "items": [
                    { "id": "i-1", "label": "Run tests", "checked": true, "tone": "ok" }
                  ]
                }
              ]
            }
          ]
        }
        """
        let panels = coreParseSessionPanelsJson(rawJson: json)
        XCTAssertEqual(panels.count, 1)
        XCTAssertEqual(panels.first?.panelId, "build-status")
        XCTAssertEqual(panels.first?.blocks.count, 2)
        if case .metrics(_, let items)? = panels.first?.blocks.first {
            XCTAssertEqual(items.first?.sparklinePoints.count, 2)
        } else {
            XCTFail("Expected metrics block with normalized sparkline points")
        }
    }

    func testScheduleCronPresetsHumanLabelsAndMarkdownCleaning() {
        XCTAssertEqual(ScheduleCronPreset.match(cron: "0 9 * * 1-5"), .weekdays9am)
        XCTAssertEqual(ScheduleCronPreset.match(cron: "*/15 * * * *"), .every15m)
        XCTAssertEqual(ScheduleCronPreset.match(cron: "7 3 * * 2"), .custom)

        XCTAssertEqual(ScheduleFormatters.humanCronLabel("*/15 * * * *"), "Every 15 min")
        XCTAssertEqual(ScheduleFormatters.humanCronLabel("0 * * * *"), "Every hour")
        XCTAssertEqual(ScheduleFormatters.humanCronLabel("0 9 * * *"), "Daily at 09:00")
        XCTAssertEqual(ScheduleFormatters.humanCronLabel("0 9 * * 1-5"), "Weekdays at 09:00")

        let dirty = """
        ## Morning Report
        | Metric | Value |
        |---|---|
        - **Status**: `green`
        """
        let cleaned = ScheduleFormatters.cleanPreviewText(dirty)
        XCTAssertFalse(cleaned.contains("##"))
        XCTAssertFalse(cleaned.contains("**"))
        XCTAssertFalse(cleaned.contains("`"))
        XCTAssertFalse(cleaned.contains("---"))
        XCTAssertTrue(cleaned.contains("Morning Report"))
        XCTAssertTrue(cleaned.contains("Status: green"))
    }

    func testFleetSchedulesParserAndMutationFence() {
        let json = """
        {
          "host_count": 2,
          "reachable_hosts": 2,
          "schedules": [
            {
              "host_id": "host-gpu",
              "host_name": "gpu-box",
              "host_web_url": "https://gpu-box.ts.net",
              "is_self": false,
              "id": "sched-1",
              "name": "Nightly Audit",
              "prompt": "Run cargo test",
              "cron_expr": "0 3 * * *",
              "agent_id": "agy",
              "cwd": "/repo",
              "reuse_session": true,
              "enabled": true
            }
          ]
        }
        """
        let parsed = coreParseFleetSchedules(rawJson: json)
        XCTAssertNotNil(parsed)
        XCTAssertEqual(parsed?.schedules.count, 1)
        XCTAssertEqual(parsed?.schedules.first?.hostName, "gpu-box")
        XCTAssertEqual(parsed?.schedules.first?.task.name, "Nightly Audit")

        var fence = ScheduleMutationFence()
        guard let t1 = fence.begin() else {
            return XCTFail("Expected first mutation token")
        }
        XCTAssertTrue(fence.isMutating)
        XCTAssertTrue(fence.isActive(token: t1))
        XCTAssertNil(fence.begin())
        fence.reset()
        XCTAssertFalse(fence.isMutating)
        XCTAssertFalse(fence.isActive(token: t1))
        XCTAssertFalse(fence.finish(token: t1))
    }

    func testScheduleActionRouterRejectsBlankReservedAndSelfTargets() {
        XCTAssertEqual(
            ScheduleActionRouter.resolve(hostId: nil, isSelf: true),
            .local
        )
        XCTAssertEqual(
            ScheduleActionRouter.resolve(hostId: "  ", isSelf: false),
            .invalid(ScheduleActionRouter.invalidRemoteHostIdMessage)
        )
        XCTAssertEqual(
            ScheduleActionRouter.resolve(hostId: "self", isSelf: false),
            .invalid(ScheduleActionRouter.invalidRemoteHostIdMessage)
        )
        XCTAssertEqual(
            ScheduleActionRouter.resolve(hostId: "LOCAL", isSelf: false),
            .invalid(ScheduleActionRouter.invalidRemoteHostIdMessage)
        )
        XCTAssertEqual(
            ScheduleActionRouter.resolve(
                hostId: "srv-local",
                isSelf: false,
                selfHostIds: ["profile-1", "srv-local"],
                selfHostNames: ["workstation"]
            ),
            .invalid(ScheduleActionRouter.invalidRemoteHostIdMessage)
        )
        XCTAssertEqual(
            ScheduleActionRouter.resolve(
                hostId: "Workstation",
                isSelf: false,
                selfHostIds: ["profile-1"],
                selfHostNames: ["workstation"]
            ),
            .invalid(ScheduleActionRouter.invalidRemoteHostIdMessage)
        )
        XCTAssertEqual(
            ScheduleActionRouter.resolve(
                hostId: " host-gpu ",
                isSelf: false,
                selfHostIds: ["profile-1", "srv-local"],
                selfHostNames: ["workstation"]
            ),
            .remote(hostId: "host-gpu")
        )
    }
}
