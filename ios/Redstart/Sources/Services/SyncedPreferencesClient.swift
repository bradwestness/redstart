import Foundation
import RedstartCore

/// Authenticated REST client for `/api/fleet/prefs` and `/api/fleet/sync`.
final class SyncedPreferencesClient: Sendable {
    static let shared = SyncedPreferencesClient()

    private static let maxResponseBytes = 128 * 1024
    private let transport: PushHttpTransport

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 8.0
        config.timeoutIntervalForResource = 12.0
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

    func fetchPrefs(
        wsUrl: String,
        token: String?
    ) async -> Result<FleetPrefsResponse, PushApiError> {
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/prefs",
            method: "GET",
            token: token,
            body: nil
        )
        return raw.flatMap { data in
            do {
                return .success(try JSONDecoder().decode(FleetPrefsResponse.self, from: data))
            } catch {
                return .failure(.serverError("Invalid host preferences response."))
            }
        }
    }

    func updatePrefs(
        wsUrl: String,
        token: String?,
        prefs: [String: String]
    ) async -> Result<FleetPrefsResponse, PushApiError> {
        struct UpdateBody: Encodable {
            let prefs: [String: String]
        }
        guard let body = try? JSONEncoder().encode(UpdateBody(prefs: prefs)) else {
            return .failure(.serverError("Failed encoding preference update."))
        }
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/prefs",
            method: "POST",
            token: token,
            body: body
        )
        return raw.flatMap { data in
            do {
                return .success(try JSONDecoder().decode(FleetPrefsResponse.self, from: data))
            } catch {
                return .failure(.serverError("Invalid preference update response."))
            }
        }
    }

    func syncFleetSettings(
        wsUrl: String,
        token: String?
    ) async -> Result<FleetSyncResponse, PushApiError> {
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/fleet/sync",
            method: "POST",
            token: token,
            body: Data("{}".utf8)
        )
        return raw.flatMap { data in
            if let decoded = try? JSONDecoder().decode(FleetSyncResponse.self, from: data) {
                return .success(decoded)
            }
            return .success(FleetSyncResponse(peersSynced: nil, peersFailed: nil))
        }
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
                case 400, 422:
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
