import Foundation
import RedstartCore

/// Authenticated REST client for `POST /api/sessions/{id}/handoff`.
final class SessionHandoffClient: Sendable {
    static let shared = SessionHandoffClient()

    private static let maxResponseBytes = 256 * 1024
    private let transport: PushHttpTransport

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 30.0
        config.timeoutIntervalForResource = 45.0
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

    func handoffSession(
        wsUrl: String,
        token: String?,
        sourceSessionId: String,
        payload: SessionHandoffRequestPayload
    ) async -> Result<SessionHandoffResponse, PushApiError> {
        let cleanSid = sourceSessionId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanSid.isEmpty else {
            return .failure(.serverError("No active session to hand off."))
        }
        guard let body = try? JSONEncoder().encode(payload) else {
            return .failure(.serverError("Failed encoding session handoff request."))
        }
        let encodedSid = encodePathSegment(cleanSid)
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/sessions/\(encodedSid)/handoff",
            token: token,
            body: body
        )
        return raw.flatMap { data in
            do {
                return .success(try JSONDecoder().decode(SessionHandoffResponse.self, from: data))
            } catch {
                return .failure(.serverError("Invalid session handoff response."))
            }
        }
    }

    private func encodePathSegment(_ raw: String) -> String {
        var allowed = CharacterSet.urlPathAllowed
        allowed.remove(charactersIn: "/?&=#%")
        return raw.addingPercentEncoding(withAllowedCharacters: allowed) ?? raw
    }

    private func requestCandidates(
        wsUrl: String,
        endpointPath: String,
        token: String?,
        body: Data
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
            req.httpMethod = "POST"
            req.httpBody = body
            req.setValue("application/json", forHTTPHeaderField: "Accept")
            req.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
            if let safeToken, !safeToken.isEmpty {
                req.setValue("Bearer \(safeToken)", forHTTPHeaderField: "Authorization")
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
