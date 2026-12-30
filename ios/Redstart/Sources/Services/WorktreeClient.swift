import Foundation
import RedstartCore

/// Authenticated REST client for `/workspace/worktrees`, `/workspace/worktrees/cleanup`, and `/api/worktrees`.
final class WorktreeClient: Sendable {
    static let shared = WorktreeClient()

    private static let maxResponseBytes = 512 * 1024
    private let transport: PushHttpTransport

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 12.0
        config.timeoutIntervalForResource = 20.0
        config.waitsForConnectivity = false
        config.httpShouldSetCookies = false
        config.urlCache = nil
        return URLSession(
            configuration: config,
            delegate: NoRedirectSessionDelegate(),
            delegateQueue: nil
        )
    }()

    init(transport: PushHttpTransport? = nil) {
        self.transport = transport ?? Self.liveTransport
    }

    func listRepoWorktrees(
        wsUrl: String,
        token: String?,
        cwd: String
    ) async -> Result<WorktreeListResponse, PushApiError> {
        let q = encodeQueryValue(cwd)
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/workspace/worktrees?cwd=\(q)",
            method: "GET",
            token: token,
            body: nil
        )
        return raw.flatMap { data in
            do {
                return .success(try JSONDecoder().decode(WorktreeListResponse.self, from: data))
            } catch {
                return .failure(.serverError("Invalid worktree list response."))
            }
        }
    }

    func createWorktree(
        wsUrl: String,
        token: String?,
        cwd: String,
        branch: String?,
        baseRef: String?
    ) async -> Result<GitWorktreeInfo, PushApiError> {
        struct CreateBody: Encodable {
            let cwd: String
            let branch: String?
            let baseRef: String?
            enum CodingKeys: String, CodingKey {
                case cwd
                case branch
                case baseRef = "base_ref"
            }
        }
        let cleanBranch = branch?.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanBase = baseRef?.trimmingCharacters(in: .whitespacesAndNewlines)
        let payload = CreateBody(
            cwd: cwd,
            branch: (cleanBranch?.isEmpty == false) ? cleanBranch : nil,
            baseRef: (cleanBase?.isEmpty == false) ? cleanBase : nil
        )
        guard let body = try? JSONEncoder().encode(payload) else {
            return .failure(.serverError("Failed encoding create worktree request."))
        }
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/workspace/worktrees",
            method: "POST",
            token: token,
            body: body
        )
        return raw.flatMap { data in
            do {
                let resp = try JSONDecoder().decode(CreateWorktreeResponse.self, from: data)
                return .success(resp.worktree)
            } catch {
                return .failure(.serverError("Invalid create worktree response."))
            }
        }
    }

    func cleanupWorktree(
        wsUrl: String,
        token: String?,
        path: String,
        mainRepoPath: String?,
        deleteBranch: Bool = true,
        force: Bool = false,
        archiveSessionId: String? = nil
    ) async -> Result<CleanupWorktreeResponse, PushApiError> {
        struct CleanupBody: Encodable {
            let path: String
            let mainRepoPath: String?
            let deleteBranch: Bool
            let force: Bool
            let archiveSessionId: String?
            enum CodingKeys: String, CodingKey {
                case path
                case mainRepoPath = "main_repo_path"
                case deleteBranch = "delete_branch"
                case force
                case archiveSessionId = "archive_session_id"
            }
        }
        let payload = CleanupBody(
            path: path,
            mainRepoPath: mainRepoPath,
            deleteBranch: deleteBranch,
            force: force,
            archiveSessionId: archiveSessionId
        )
        guard let body = try? JSONEncoder().encode(payload) else {
            return .failure(.serverError("Failed encoding worktree cleanup request."))
        }
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/workspace/worktrees/cleanup",
            method: "POST",
            token: token,
            body: body
        )
        return raw.flatMap { data in
            do {
                return .success(try JSONDecoder().decode(CleanupWorktreeResponse.self, from: data))
            } catch {
                return .failure(.serverError("Invalid worktree cleanup response."))
            }
        }
    }

    private func encodeQueryValue(_ raw: String) -> String {
        var allowed = CharacterSet.urlQueryAllowed
        allowed.remove(charactersIn: "&=?+#")
        return raw.addingPercentEncoding(withAllowedCharacters: allowed) ?? raw
    }

    private func requestCandidates(
        wsUrl: String,
        endpointPath: String,
        method: String,
        token: String?,
        body: Data?
    ) async -> Result<Data, PushApiError> {
        let trimmed = wsUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .failure(.invalidHostUrl) }
        let urls = candidateHttpEndpoints(wsUrl: trimmed, endpointPath: endpointPath)
            .compactMap(URL.init(string:))
        guard !urls.isEmpty else { return .failure(.invalidHostUrl) }

        let safeToken: String? = HostUrlResolver.isSafeTokenTransport(trimmed)
            ? token?.trimmingCharacters(in: .whitespacesAndNewlines)
            : nil

        var lastError: PushApiError = .transportError("Unable to reach host.")
        for url in urls {
            var req = URLRequest(url: url)
            req.httpMethod = method
            req.setValue("application/json", forHTTPHeaderField: "Accept")
            if let safeToken, !safeToken.isEmpty {
                req.setValue("Bearer \(safeToken)", forHTTPHeaderField: "Authorization")
            }
            if let body {
                req.httpBody = body
                req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
            }
            do {
                let (data, http) = try await transport(req)
                switch http.statusCode {
                case 200...299:
                    return .success(data)
                case 401:
                    return .failure(.unauthorized)
                case 403:
                    return .failure(.forbidden)
                case 400, 404, 409, 422:
                    let msg = PushAndSpeakersParser.extractServerError(data)
                        ?? "HTTP \(http.statusCode)"
                    return .failure(.serverError(msg))
                default:
                    let detail = PushAndSpeakersParser.extractServerError(data)
                    lastError = .serverError(detail ?? "HTTP \(http.statusCode)")
                }
            } catch {
                lastError = .transportError(error.localizedDescription)
            }
        }
        return .failure(lastError)
    }

    private static let liveTransport: PushHttpTransport = { request in
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw URLError(.badServerResponse)
        }
        if data.count > maxResponseBytes {
            throw URLError(.dataLengthExceedsMaximum)
        }
        return (data, http)
    }
}
