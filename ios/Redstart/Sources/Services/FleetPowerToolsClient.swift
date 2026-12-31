import Foundation
import RedstartCore

/// Authenticated REST client for Worktree Teleport, Fleet Matrix Verify, and Pending Human Ops.
final class FleetPowerToolsClient: Sendable {
    static let shared = FleetPowerToolsClient()

    private static let maxResponseBytes = 512 * 1024
    private let transport: PushHttpTransport

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 60.0
        config.timeoutIntervalForResource = 120.0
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

    // MARK: - Worktree Teleport

    func teleportWorktree(
        wsUrl: String,
        token: String?,
        request: FleetTeleportRequestPayload
    ) async -> Result<FleetTeleportResult, PushApiError> {
        guard let body = try? JSONEncoder().encode(request) else {
            return .failure(.serverError("Failed encoding teleport request."))
        }
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/teleport",
            method: "POST",
            token: token,
            body: body
        ).flatMap { data in
            do {
                return .success(try JSONDecoder().decode(FleetTeleportResult.self, from: data))
            } catch {
                return .failure(.serverError("Invalid teleport response."))
            }
        }
    }

    // MARK: - Matrix Verify

    func fetchMatrixTargets(
        wsUrl: String,
        token: String?,
        cwd: String
    ) async -> Result<MatrixTargetsPayload, PushApiError> {
        let encodedCwd = encodeQueryValue(cwd)
        let path = encodedCwd.isEmpty
            ? "/api/fleet/matrix/targets"
            : "/api/fleet/matrix/targets?cwd=\(encodedCwd)"
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: path,
            method: "GET",
            token: token,
            body: nil
        ).flatMap { data in
            do {
                return .success(try JSONDecoder().decode(MatrixTargetsPayload.self, from: data))
            } catch {
                return .failure(.serverError("Invalid matrix targets response."))
            }
        }
    }

    func listMatrixRuns(
        wsUrl: String,
        token: String?
    ) async -> Result<[MatrixRunSnapshotItem], PushApiError> {
        await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/matrix",
            method: "GET",
            token: token,
            body: nil
        ).flatMap { data in
            do {
                return .success(try JSONDecoder().decode(MatrixRunsListResponse.self, from: data).runs)
            } catch {
                return .failure(.serverError("Invalid matrix runs response."))
            }
        }
    }

    func fetchMatrixRun(
        wsUrl: String,
        token: String?,
        id: String
    ) async -> Result<MatrixRunSnapshotItem, PushApiError> {
        let encoded = encodePathSegment(id)
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/matrix/\(encoded)",
            method: "GET",
            token: token,
            body: nil
        ).flatMap { data in
            do {
                return .success(try JSONDecoder().decode(MatrixRunSnapshotItem.self, from: data))
            } catch {
                return .failure(.serverError("Invalid matrix run snapshot."))
            }
        }
    }

    func startMatrixRun(
        wsUrl: String,
        token: String?,
        request: MatrixRunRequestPayload
    ) async -> Result<MatrixRunSnapshotItem, PushApiError> {
        guard let body = try? JSONEncoder().encode(request) else {
            return .failure(.serverError("Failed encoding matrix run request."))
        }
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/matrix",
            method: "POST",
            token: token,
            body: body
        ).flatMap { data in
            do {
                return .success(try JSONDecoder().decode(MatrixRunSnapshotItem.self, from: data))
            } catch {
                return .failure(.serverError("Invalid matrix launch response."))
            }
        }
    }

    // MARK: - Pending Fleet Ops

    func listPendingOps(
        wsUrl: String,
        token: String?
    ) async -> Result<[PendingHumanOpItem], PushApiError> {
        await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/ops/pending",
            method: "GET",
            token: token,
            body: nil
        ).flatMap { data in
            do {
                return .success(try JSONDecoder().decode(PendingHumanOpsResponse.self, from: data).pending)
            } catch {
                return .failure(.serverError("Invalid pending ops response."))
            }
        }
    }

    func respondToPendingOp(
        wsUrl: String,
        token: String?,
        id: String,
        payload: HumanOpRespondPayload
    ) async -> Result<Void, PushApiError> {
        guard let body = try? JSONEncoder().encode(payload) else {
            return .failure(.serverError("Failed encoding op response."))
        }
        let encoded = encodePathSegment(id)
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/ops/\(encoded)/respond",
            method: "POST",
            token: token,
            body: body
        ).map { _ in () }
    }

    // MARK: - Shared HTTP Transport

    private func requestCandidates(
        wsUrl: String,
        endpointPath: String,
        method: String,
        token: String?,
        body: Data?
    ) async -> Result<Data, PushApiError> {
        let candidates = candidateHttpEndpoints(wsUrl: wsUrl, endpointPath: endpointPath)
        guard !candidates.isEmpty else { return .failure(.invalidHostUrl) }

        let safeToken: String? = {
            guard let t = token?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty else {
                return nil
            }
            return HostUrlResolver.isSafeTokenTransport(wsUrl) ? t : nil
        }()

        var lastError: PushApiError = .transportError("Host unreachable.")
        for urlStr in candidates {
            guard let url = URL(string: urlStr) else { continue }
            var req = URLRequest(url: url)
            req.httpMethod = method
            req.setValue("application/json", forHTTPHeaderField: "Accept")
            if let safeToken {
                req.setValue("Bearer \(safeToken)", forHTTPHeaderField: "Authorization")
            }
            if let body {
                req.httpBody = body
                req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            }

            do {
                let (data, http) = try await transport(req)
                if data.count > Self.maxResponseBytes {
                    return .failure(.serverError("Response exceeded size limit."))
                }
                switch http.statusCode {
                case 200...299:
                    return .success(data)
                case 401:
                    return .failure(.unauthorized)
                case 403:
                    return .failure(.forbidden)
                case 404:
                    lastError = .serverError(Self.extractErrorMessage(data) ?? "Endpoint not supported on this host.")
                    continue
                default:
                    let msg = Self.extractErrorMessage(data) ?? "Request failed (HTTP \(http.statusCode))."
                    return .failure(.serverError(msg))
                }
            } catch {
                lastError = .transportError(error.localizedDescription)
            }
        }
        return .failure(lastError)
    }

    private func encodePathSegment(_ raw: String) -> String {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove(charactersIn: "/?#")
        return raw.addingPercentEncoding(withAllowedCharacters: allowed) ?? raw
    }

    private func encodeQueryValue(_ raw: String) -> String {
        var allowed = CharacterSet.urlQueryAllowed
        allowed.remove(charactersIn: "&=?+#")
        return raw.addingPercentEncoding(withAllowedCharacters: allowed) ?? raw
    }

    private static func extractErrorMessage(_ data: Data) -> String? {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let err = obj["error"] as? String
        else { return nil }
        let trimmed = err.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static let liveTransport: PushHttpTransport = { request in
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw PushApiError.transportError("Non-HTTP response.")
        }
        return (data, http)
    }
}
