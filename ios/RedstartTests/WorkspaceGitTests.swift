import Foundation
import RedstartCore
import SwiftUI
import XCTest
@testable import Redstart

final class WorkspaceGitTests: XCTestCase {
    func testGitChangeBucketsPartitionsStagedUnstagedAndUntracked() {
        let files: [CoreGitFileChange] = [
            CoreGitFileChange(
                path: "src/staged_only.rs",
                status: "M",
                staged: true,
                added: 4,
                removed: 1,
                binary: false,
                generated: false,
                vendored: false,
                oldPath: nil,
                indexStatus: "M",
                worktreeStatus: nil
            ),
            CoreGitFileChange(
                path: "src/partial.rs",
                status: "MM",
                staged: true,
                added: 10,
                removed: 2,
                binary: false,
                generated: false,
                vendored: false,
                oldPath: nil,
                indexStatus: "M",
                worktreeStatus: "M"
            ),
            CoreGitFileChange(
                path: "src/unstaged.rs",
                status: "M",
                staged: false,
                added: 2,
                removed: 0,
                binary: false,
                generated: false,
                vendored: false,
                oldPath: nil,
                indexStatus: nil,
                worktreeStatus: "M"
            ),
            CoreGitFileChange(
                path: "docs/new.md",
                status: "??",
                staged: false,
                added: 0,
                removed: 0,
                binary: false,
                generated: false,
                vendored: false,
                oldPath: nil,
                indexStatus: nil,
                worktreeStatus: "?"
            ),
            CoreGitFileChange(
                path: "plates/std/.trn/math.trn",
                status: "M",
                staged: false,
                added: 24,
                removed: 6,
                binary: false,
                generated: true,
                vendored: false,
                oldPath: nil,
                indexStatus: nil,
                worktreeStatus: "M"
            ),
            CoreGitFileChange(
                path: "vendor/lib.js",
                status: "M",
                staged: false,
                added: 5,
                removed: 1,
                binary: false,
                generated: false,
                vendored: true,
                oldPath: nil,
                indexStatus: nil,
                worktreeStatus: "M"
            ),
        ]

        let buckets = GitChangeBuckets.partition(files)
        XCTAssertEqual(buckets.staged.map(\.file.path), ["src/staged_only.rs", "src/partial.rs"])
        XCTAssertEqual(buckets.unstaged.map(\.file.path), ["src/partial.rs", "src/unstaged.rs"])
        XCTAssertEqual(buckets.untracked.map(\.file.path), ["docs/new.md"])
        XCTAssertEqual(buckets.generated.map(\.file.path), ["plates/std/.trn/math.trn", "vendor/lib.js"])
        XCTAssertEqual(buckets.generatedSectionTitle, "Generated & Vendored")
        XCTAssertEqual(buckets.totalUniqueFiles, 6)
        XCTAssertFalse(buckets.isEmpty)
        XCTAssertFalse(buckets.allGeneratedStaged)
        XCTAssertEqual(buckets.generated.first?.canStage, true)
        XCTAssertEqual(buckets.generated.first?.canDiscard, true)

        // Partially staged file produces distinct stable IDs across Staged and Unstaged sections.
        let stagedPartial = buckets.staged.first { $0.file.path == "src/partial.rs" }
        let unstagedPartial = buckets.unstaged.first { $0.file.path == "src/partial.rs" }
        XCTAssertNotEqual(stagedPartial?.id, unstagedPartial?.id)
        XCTAssertEqual(stagedPartial?.canUnstage, true)
        XCTAssertEqual(stagedPartial?.canDiscard, false)
        XCTAssertEqual(unstagedPartial?.canStage, true)
        XCTAssertEqual(unstagedPartial?.canDiscard, true)
    }

    func testCoreGitJsonParsersRoundTrip() {
        let statusJson = """
        {
          "is_repo": true,
          "branch": "feat/ios-workspace-git-inspector",
          "ahead": 2,
          "behind": 1,
          "files": [
            { "path": "ios/App.swift", "status": "M", "staged": false, "added": 12, "removed": 3, "binary": false }
          ]
        }
        """
        let status = coreParseGitStatus(rawJson: statusJson)
        XCTAssertNotNil(status)
        XCTAssertEqual(status?.isRepo, true)
        XCTAssertEqual(status?.branch, "feat/ios-workspace-git-inspector")
        XCTAssertEqual(status?.ahead, 2)
        XCTAssertEqual(status?.behind, 1)
        XCTAssertEqual(status?.files.count, 1)

        let metaJson = """
        {
          "is_repo": true,
          "repo_root": "/repo",
          "branch": "main",
          "detached": false,
          "upstream": "origin/main",
          "remotes": ["origin"],
          "ahead": 0,
          "behind": 0,
          "branches": [
            { "name": "main", "is_current": true, "upstream": "origin/main", "ahead": 0, "behind": 0 }
          ],
          "stashes": [
            { "ref_name": "stash@{0}", "index": 0, "message": "WIP", "age": "2m ago" }
          ],
          "staged_count": 1,
          "unstaged_count": 2,
          "untracked_count": 0
        }
        """
        let meta = coreParseGitRepoMeta(rawJson: metaJson)
        XCTAssertNotNil(meta)
        XCTAssertEqual(meta?.branches.first?.name, "main")
        XCTAssertEqual(meta?.stashes.first?.refName, "stash@{0}")
    }

    func testGitActionBannerFiltersUnsafeRemoteUrls() {
        let result = CoreGitActionResult(
            ok: true,
            action: "sync:push",
            summary: "Pushed commits",
            output: "remote: Create PR",
            remoteUrls: [
                CoreRemoteActionUrl(url: "https://github.com/bradwestness/redstart/pull/new/feat", label: "Create PR"),
                CoreRemoteActionUrl(url: "javascript:alert(1)", label: "Evil JS"),
                CoreRemoteActionUrl(url: "redstart://connect?url=ws://evil", label: "Deep Link"),
                CoreRemoteActionUrl(url: "http://evil.example.com/phish", label: "Plain HTTP"),
            ]
        )

        let banner = GitActionBanner.from(result: result)
        XCTAssertTrue(banner.ok)
        XCTAssertEqual(banner.safeRemoteUrls.count, 1)
        XCTAssertEqual(banner.safeRemoteUrls.first?.label, "Create PR")
    }

    func testParsedDiffSectionsSplitsMultiFileUnifiedDiff() {
        let patch = """
        diff --git a/src/a.rs b/src/a.rs
        --- a/src/a.rs
        +++ b/src/a.rs
        @@ -1,2 +1,3 @@
         fn main() {
        -    println!("old");
        +    println!("new");
        +    println!("extra");
         }
        diff --git a/src/b.rs b/src/b.rs
        --- a/src/b.rs
        +++ b/src/b.rs
        @@ -1 +1 @@
        -let x = 1;
        +let x = 2;
        """

        let sections = ParsedDiffSection.parseSections(from: patch, fallbackPath: "fallback.rs")
        XCTAssertEqual(sections.count, 2)
        XCTAssertEqual(sections[0].path, "src/a.rs")
        XCTAssertEqual(sections[0].summary.added, 2)
        XCTAssertEqual(sections[0].summary.removed, 1)
        XCTAssertFalse(sections[0].rows.isEmpty)
        XCTAssertEqual(sections[1].path, "src/b.rs")
        XCTAssertEqual(sections[1].summary.added, 1)
        XCTAssertEqual(sections[1].summary.removed, 1)
    }

    func testSemanticSyntaxRendererHandlesOutOfBoundsAndEmojiSafely() {
        let line = "let rocket = \"🚀\";"
        let spans: [CoreSemanticSpan] = [
            CoreSemanticSpan(start: 0, length: 3, kind: 1),
            // Intentionally out-of-bounds + negative shift to verify graceful clamping.
            CoreSemanticSpan(start: 100, length: 50, kind: 3),
            CoreSemanticSpan(start: -4, length: 6, kind: 2),
        ]
        let intraline: [CoreIntralineRange] = [
            CoreIntralineRange(start: 14, length: 2),
            CoreIntralineRange(start: 999, length: 5),
        ]

        let rendered = SemanticSyntaxRenderer.highlightLine(
            line,
            spans: spans,
            intraline: intraline,
            intralineBg: WorkspaceSyntaxPalette.dark.addIntralineBg,
            shiftUtf16: 0,
            palette: .dark
        )
        XCTAssertEqual(String(rendered.characters), line)
    }

    func testWorkspaceFormattersCoverEdgeCases() {
        let split = WorkspaceFormatters.splitPath("ios/Redstart/Sources/Views/WorkspaceInspectorSheet.swift")
        XCTAssertEqual(split.directory, "ios/Redstart/Sources/Views")
        XCTAssertEqual(split.fileName, "WorkspaceInspectorSheet.swift")

        let rootFile = WorkspaceFormatters.splitPath("Cargo.toml")
        XCTAssertEqual(rootFile.directory, "")
        XCTAssertEqual(rootFile.fileName, "Cargo.toml")

        XCTAssertEqual(WorkspaceFormatters.formatByteCount(512), "512 B")
        XCTAssertEqual(WorkspaceFormatters.formatByteCount(2048), "2.0 KB")
        XCTAssertEqual(WorkspaceFormatters.formatAheadBehind(ahead: 3, behind: 1), "↑3 ↓1")
        XCTAssertNil(WorkspaceFormatters.formatAheadBehind(ahead: 0, behind: 0))

        let now = Date(timeIntervalSince1970: 1_700_000_000)
        XCTAssertEqual(
            WorkspaceFormatters.formatCommitAge(timestampSeconds: 1_700_000_000 - 30, now: now),
            "just now"
        )
        XCTAssertEqual(
            WorkspaceFormatters.formatCommitAge(timestampSeconds: 1_700_000_000 - 7200, now: now),
            "2h ago"
        )
        XCTAssertEqual(WorkspaceFormatters.badgeRole(for: "A"), .added)
        XCTAssertEqual(WorkspaceFormatters.badgeRole(for: "D"), .deleted)
        XCTAssertEqual(WorkspaceFormatters.badgeRole(for: "??"), .untracked)
        XCTAssertEqual(WorkspaceFormatters.effectiveCwd(""), ".")
        XCTAssertEqual(WorkspaceFormatters.effectiveCwd("   \n "), ".")
        XCTAssertEqual(WorkspaceFormatters.effectiveCwd(" /repo/a "), "/repo/a")
        XCTAssertEqual(
            WorkspaceFormatters.fileIconName(for: "plates/std/.trn/core.trn"),
            "chevron.left.forwardslash.chevron.right"
        )
    }

    func testWorkspaceFileNestingGroupsAndExpandsSiblingChildren() {
        let files = ["src/App.cs.v.md", "src/App.g.cs", "src/App.Extra.g.cs", "README.md"]
        let groups = [
            CoreFileNestingGroup(parent: "src/App.cs.v.md", children: ["src/App.g.cs", "src/App.Extra.g.cs"]),
        ]

        let collapsed = WorkspaceFileNesting.flatten(
            files: files,
            nestedGroups: groups,
            expandedParents: [],
            expandAll: false
        )
        XCTAssertEqual(collapsed.map(\.path), ["src/App.cs.v.md", "README.md"])
        XCTAssertEqual(collapsed.first?.nestedCount, 2)
        XCTAssertEqual(collapsed.first?.isNestedExpanded, false)

        let expanded = WorkspaceFileNesting.flatten(
            files: files,
            nestedGroups: groups,
            expandedParents: ["src/App.cs.v.md"],
            expandAll: false
        )
        XCTAssertEqual(
            expanded.map(\.path),
            ["src/App.cs.v.md", "src/App.Extra.g.cs", "src/App.g.cs", "README.md"]
        )
        XCTAssertEqual(expanded[1].isNestedChild, true)
        XCTAssertEqual(expanded[2].isNestedChild, true)

        let defaultExpanded = WorkspaceFileNesting.flatten(
            files: files,
            nestedGroups: groups,
            expandedParents: [],
            expandAll: false,
            nestedExpandDefault: true
        )
        XCTAssertEqual(defaultExpanded.count, 4)
        let manualCollapsed = WorkspaceFileNesting.flatten(
            files: files,
            nestedGroups: groups,
            expandedParents: [],
            expandAll: false,
            nestedExpandDefault: true,
            collapsedParents: ["src/App.cs.v.md"]
        )
        XCTAssertEqual(manualCollapsed.map(\.path), ["src/App.cs.v.md", "README.md"])
    }

    func testGitPushPlanHonorsConfiguredUpstreamAndSetsUpstreamWhenMissing() {
        let withUpstream = CoreGitRepoMeta(
            isRepo: true,
            repoRoot: "/repo",
            branch: "feat",
            detached: false,
            upstream: "fork/feat",
            remotes: ["origin", "fork"],
            ahead: 2,
            behind: 0,
            branches: [],
            stashes: [],
            stagedCount: 0,
            unstagedCount: 0,
            untrackedCount: 0
        )
        let trackedPlan = GitPushPlan.resolve(meta: withUpstream)
        XCTAssertEqual(trackedPlan.branchLabel, "feat")
        XCTAssertEqual(trackedPlan.upstream, "fork/feat")
        XCTAssertNil(trackedPlan.remote)
        XCTAssertFalse(trackedPlan.setUpstream)
        XCTAssertEqual(trackedPlan.confirmationMessage, "Push 'feat' to fork/feat?")

        let renamedUpstream = CoreGitRepoMeta(
            isRepo: true,
            repoRoot: "/repo",
            branch: "wip",
            detached: false,
            upstream: "origin/main",
            remotes: ["origin"],
            ahead: 1,
            behind: 0,
            branches: [],
            stashes: [],
            stagedCount: 0,
            unstagedCount: 0,
            untrackedCount: 0
        )
        let renamedPlan = GitPushPlan.resolve(meta: renamedUpstream)
        XCTAssertNil(renamedPlan.remote)
        XCTAssertFalse(renamedPlan.setUpstream)
        XCTAssertEqual(renamedPlan.confirmationMessage, "Push 'wip' to origin/main?")

        let untrackedBranch = CoreGitRepoMeta(
            isRepo: true,
            repoRoot: "/repo",
            branch: "feat/new",
            detached: false,
            upstream: "   ",
            remotes: ["upstream", "origin"],
            ahead: 0,
            behind: 0,
            branches: [],
            stashes: [],
            stagedCount: 0,
            unstagedCount: 0,
            untrackedCount: 0
        )
        let publishPlan = GitPushPlan.resolve(meta: untrackedBranch)
        XCTAssertNil(publishPlan.upstream)
        XCTAssertEqual(publishPlan.remote, "upstream")
        XCTAssertTrue(publishPlan.setUpstream)
        XCTAssertEqual(publishPlan.confirmationMessage, "Push 'feat/new' and set upstream on upstream?")

        let noRemotes = CoreGitRepoMeta(
            isRepo: true,
            repoRoot: "/repo",
            branch: nil,
            detached: true,
            upstream: nil,
            remotes: [],
            ahead: 0,
            behind: 0,
            branches: [],
            stashes: [],
            stagedCount: 0,
            unstagedCount: 0,
            untrackedCount: 0
        )
        let detachedPlan = GitPushPlan.resolve(meta: noRemotes)
        XCTAssertEqual(detachedPlan.branchLabel, "HEAD")
        XCTAssertNil(detachedPlan.remote)
        XCTAssertTrue(detachedPlan.setUpstream)
        XCTAssertEqual(detachedPlan.confirmationMessage, "Push 'HEAD' and set upstream on origin?")
    }

    func testGitMutationFenceRejectsOverlapsAndFencesEpochHostAndCwdChanges() {
        var fence = GitMutationFence()
        let repoA = WorkspaceOperationContext(epoch: 1, hostId: "host-1", cwd: "/repo-a")
        let repoB = WorkspaceOperationContext(epoch: 1, hostId: "host-1", cwd: "/repo-b")
        let epoch2 = WorkspaceOperationContext(epoch: 2, hostId: "host-1", cwd: "/repo-a")

        // First mutation acquires lock; overlapping call is rejected.
        let token1 = fence.tryBegin()
        XCTAssertNotNil(token1)
        XCTAssertTrue(fence.isMutating)
        XCTAssertNil(fence.tryBegin())

        // Reconnect / epoch bump resets lock for the new epoch so a new mutation can run.
        fence.resetForContextChange()
        XCTAssertFalse(fence.isMutating)
        let token2 = fence.tryBegin()
        XCTAssertNotNil(token2)
        XCTAssertNotEqual(token1, token2)

        // Late completion of token1 from epoch 1 must NOT clear token2's lock or apply UI updates.
        let appliedStale = fence.finish(
            token: token1!,
            startedContext: repoA,
            currentContext: epoch2
        )
        XCTAssertFalse(appliedStale)
        XCTAssertTrue(fence.isMutating)
        XCTAssertEqual(fence.activeToken, token2)

        // Completion of token2 on matching epoch2 clears the lock and applies updates.
        let appliedCurrent = fence.finish(
            token: token2!,
            startedContext: epoch2,
            currentContext: epoch2
        )
        XCTAssertTrue(appliedCurrent)
        XCTAssertFalse(fence.isMutating)

        // Same-epoch cwd switch (openSession) prevents /repo-a completion from overwriting /repo-b.
        let token3 = fence.tryBegin()!
        let appliedAcrossCwd = fence.finish(
            token: token3,
            startedContext: repoA,
            currentContext: repoB
        )
        XCTAssertFalse(appliedAcrossCwd)
        XCTAssertFalse(fence.isMutating)
    }

    func testGitMutationFenceHoldsLockAcrossPostMutationReloadAndRejectsAbandonment() {
        var fence = GitMutationFence()
        let repoA = WorkspaceOperationContext(epoch: 1, hostId: "host-1", cwd: "/repo-a")
        let repoB = WorkspaceOperationContext(epoch: 1, hostId: "host-1", cwd: "/repo-b")

        // Mutation RPC finishes; isCurrent keeps lock held during post-mutation status/meta reload.
        let token1 = fence.tryBegin()!
        XCTAssertTrue(fence.isCurrent(token: token1, startedContext: repoA, currentContext: repoA))
        XCTAssertTrue(fence.isMutating)
        XCTAssertNil(fence.tryBegin())

        // Once post-mutation reload completes, finish releases the lock and permits applying banner.
        XCTAssertTrue(fence.finish(token: token1, startedContext: repoA, currentContext: repoA))
        XCTAssertFalse(fence.isMutating)
        // Idempotent defer release after finish is a safe no-op.
        fence.release(token: token1)
        XCTAssertFalse(fence.isMutating)

        // ABA context switch (repoA -> repoB -> repoA) invalidates token2 even when back on repoA.
        let token2 = fence.tryBegin()!
        fence.resetForContextChange()
        let token3 = fence.tryBegin()!
        XCTAssertFalse(fence.isCurrent(token: token2, startedContext: repoA, currentContext: repoA))
        XCTAssertFalse(fence.finish(token: token2, startedContext: repoA, currentContext: repoA))
        fence.release(token: token2)
        XCTAssertEqual(fence.activeToken, token3)
        XCTAssertTrue(fence.isMutating)

        // Early exit on context mismatch releases token3 via defer when resetForContextChange has not run yet.
        XCTAssertFalse(fence.isCurrent(token: token3, startedContext: repoA, currentContext: repoB))
        fence.release(token: token3)
        XCTAssertFalse(fence.isMutating)
    }
}
