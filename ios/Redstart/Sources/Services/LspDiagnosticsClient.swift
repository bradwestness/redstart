import Foundation
import RedstartCore

/// Authenticated REST client for `/api/workspace/lsp/status` and `/api/workspace/diagnostics`.
final class LspDiagnosticsClient: Sendable {
    static let shared = LspDiagnosticsClient()

    private static let maxResponseBytes = 512 * 1024
    private let transport: PushHttpTransport

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 15.0
        config.timeoutIntervalForResource = 25.0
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

    func fetchStatus(
        wsUrl: String,
        token: String?,
        cwd: String
    ) async -> Result<LspWorkspaceStatusPayload, PushApiError> {
        let path = "/api/workspace/lsp/status?cwd=\(encodeQueryValue(cwd))"
        return await requestCandidates(wsUrl: wsUrl, endpointPath: path, token: token).flatMap { data in
            do {
                return .success(try JSONDecoder().decode(LspWorkspaceStatusPayload.self, from: data))
            } catch {
                return .failure(.serverError("Invalid LSP status response."))
            }
        }
    }

    func fetchDiagnostics(
        wsUrl: String,
        token: String?,
        cwd: String,
        filePath: String? = nil,
        severity: LspSeverityLevel? = nil
    ) async -> Result<LspDiagnosticsPayload, PushApiError> {
        var params = ["cwd=\(encodeQueryValue(cwd))"]
        if let filePath = filePath?.trimmingCharacters(in: .whitespacesAndNewlines), !filePath.isEmpty {
            params.append("path=\(encodeQueryValue(filePath))")
        }
        if let severity {
            params.append("severity=\(severity.rawValue)")
        }
        let path = "/api/workspace/diagnostics?\(params.joined(separator: "&"))"
        return await requestCandidates(wsUrl: wsUrl, endpointPath: path, token: token).flatMap { data in
            do {
                return .success(try JSONDecoder().decode(LspDiagnosticsPayload.self, from: data))
            } catch {
                return .failure(.serverError("Invalid LSP diagnostics response."))
            }
        }
    }

    private func requestCandidates(
        wsUrl: String,
        endpointPath: String,
        token: String?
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
            req.httpMethod = "GET"
            req.setValue("application/json", forHTTPHeaderField: "Accept")
            if let safeToken {
                req.setValue("Bearer \(safeToken)", forHTTPHeaderField: "Authorization")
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
                    lastError = .serverError("LSP diagnostics endpoint unavailable on this host.")
                    continue
                default:
                    let msg = Self.extractErrorMessage(data) ?? "LSP request failed (HTTP \(http.statusCode))."
                    return .failure(.serverError(msg))
                }
            } catch {
                lastError = .transportError(error.localizedDescription)
            }
        }
        return .failure(lastError)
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
