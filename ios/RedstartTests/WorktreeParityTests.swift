import Foundation
import XCTest
@testable import Redstart

final class WorktreeParityTests: XCTestCase {
    func testDecodesWorktreeListAndFormatsStatusSummary() throws {
        let json = Data("""
        {
          "is_repo": true,
          "main_repo_path": "/home/brad/source/repos/redstart",
          "default_base_ref": "main",
          "worktrees": [
            {
              "path": "/home/brad/source/repos/redstart",
              "main_repo_path": "/home/brad/source/repos/redstart",
              "branch": "main",
              "head_sha": "abc123",
              "is_main": true,
              "is_managed": false,
              "is_dirty": false,
              "is_merged": true,
              "base_ref": "main",
              "ahead": 0,
              "behind": 0,
              "locked": false,
              "prunable": false
            },
            {
              "path": "/home/brad/source/repos/.redstart-worktrees/feat-ios",
              "main_repo_path": "/home/brad/source/repos/redstart",
              "branch": "feat/ios",
              "head_sha": "def456",
              "is_main": false,
              "is_managed": true,
              "is_dirty": true,
              "is_merged": false,
              "base_ref": "main",
              "ahead": 2,
              "behind": 1,
              "locked": false,
              "prunable": false
            }
          ]
        }
        """.utf8)
        let decoded = try JSONDecoder().decode(WorktreeListResponse.self, from: json)
        XCTAssertTrue(decoded.isRepo)
        XCTAssertEqual(decoded.defaultBaseRef, "main")
        XCTAssertEqual(decoded.worktrees.count, 2)
        XCTAssertEqual(WorktreeDisplayHelper.displayTitle(for: decoded.worktrees[1]), "feat/ios")
        XCTAssertEqual(WorktreeDisplayHelper.statusSummary(for: decoded.worktrees[1]), "Dirty · +2 · -1")
        XCTAssertEqual(WorktreeDisplayHelper.statusSummary(for: decoded.worktrees[0]), "Merged")
    }

    func testClientCreatesListsAndCleansUpWorktreeWithConflictHandling() async {
        let client = WorktreeClient { req in
            let url = req.url ?? URL(string: "https://bazzite.tail.ts.net/workspace/worktrees")!
            if url.path.hasSuffix("/cleanup") {
                let resp = HTTPURLResponse(url: url, statusCode: 409, httpVersion: nil, headerFields: nil)!
                return (
                    Data("{\"error\":\"Cannot clean up worktree while an agent turn is active in it.\"}".utf8),
                    resp
                )
            }
            let resp = HTTPURLResponse(url: url, statusCode: 201, httpVersion: nil, headerFields: nil)!
            let created = Data("""
            {
              "worktree": {
                "path": "/home/brad/source/repos/.redstart-worktrees/wt-1",
                "main_repo_path": "/home/brad/source/repos/redstart",
                "branch": "redstart/wt-1",
                "head_sha": "111222",
                "is_main": false,
                "is_managed": true,
                "is_dirty": false,
                "is_merged": false,
                "base_ref": "main",
                "ahead": 0,
                "behind": 0,
                "locked": false,
                "prunable": false
              }
            }
            """.utf8)
            return (created, resp)
        }

        let createdRes = await client.createWorktree(
            wsUrl: "wss://bazzite.tail.ts.net/acp",
            token: "tok-1",
            cwd: "/home/brad/source/repos/redstart",
            branch: "redstart/wt-1",
            baseRef: "main"
        )
        switch createdRes {
        case .success(let wt):
            XCTAssertEqual(wt.branch, "redstart/wt-1")
            XCTAssertEqual(wt.path, "/home/brad/source/repos/.redstart-worktrees/wt-1")
        case .failure(let err):
            XCTFail("Unexpected failure: \(err)")
        }

        let cleanupRes = await client.cleanupWorktree(
            wsUrl: "wss://bazzite.tail.ts.net/acp",
            token: "tok-1",
            path: "/home/brad/source/repos/.redstart-worktrees/wt-1",
            mainRepoPath: "/home/brad/source/repos/redstart"
        )
        switch cleanupRes {
        case .failure(let err):
            XCTAssertEqual(
                err,
                .serverError("Cannot clean up worktree while an agent turn is active in it.")
            )
        case .success:
            XCTFail("Expected 409 conflict failure")
        }
    }
}
