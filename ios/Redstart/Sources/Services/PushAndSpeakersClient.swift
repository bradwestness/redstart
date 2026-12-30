import Foundation
import RedstartCore

enum PushApiError: Error, Equatable, LocalizedError, Sendable {
    case invalidHostUrl
    case unauthorized
    case forbidden
    case serverError(String)
    case transportError(String)

    var errorDescription: String? {
        switch self {
        case .invalidHostUrl: "Connect to a valid Redstart host first."
        case .unauthorized: "Unauthorized: check this host's access token."
        case .forbidden: "Forbidden: insufficient host capability."
        case .serverError(let msg): msg
        case .transportError(let msg): msg
        }
    }
}

typealias PushHttpTransport = @Sendable (_ request: URLRequest) async throws -> (Data, HTTPURLResponse)

/// Authenticated REST client for `/api/push/*` and `/api/speakers/*` on the connected Redstart host.
final class PushAndSpeakersClient: Sendable {
    static let shared = PushAndSpeakersClient()

    private static let maxResponseBytes = 256 * 1024
    private let transport: PushHttpTransport

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 10.0
        config.timeoutIntervalForResource = 15.0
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

    func listEndpoints(
        wsUrl: String,
        token: String?
    ) async -> Result<PushEndpointsResponse, PushApiError> {
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/push/endpoints",
            method: "GET",
            token: token,
            body: nil
        )
        return raw.flatMap { data in
            do {
                return .success(try PushAndSpeakersParser.decodeEndpointsResponse(data))
            } catch {
                return .failure(.serverError("Invalid push endpoints response."))
            }
        }
    }

    func upsertEndpoint(
        wsUrl: String,
        token: String?,
        payload: PushUpsertPayload
    ) async -> Result<Void, PushApiError> {
        guard let body = try? JSONEncoder().encode(payload) else {
            return .failure(.serverError("Failed encoding push target."))
        }
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/push/endpoints",
            method: "POST",
            token: token,
            body: body
        ).map { _ in () }
    }

    func deleteEndpoint(
        wsUrl: String,
        token: String?,
        id: String
    ) async -> Result<Void, PushApiError> {
        let encoded = encodePathSegment(id)
        return await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/push/endpoints/\(encoded)",
            method: "DELETE",
            token: token,
            body: nil
        ).map { _ in () }
    }

    func testEndpoint(
        wsUrl: String,
        token: String?,
        id: String
    ) async -> Result<PushTestOutcome, PushApiError> {
        let encoded = encodePathSegment(id)
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/push/endpoints/\(encoded)/test",
            method: "POST",
            token: token,
            body: Data("{}".utf8)
        )
        return raw.flatMap { data in
            do {
                return .success(try PushAndSpeakersParser.decodeTestOutcome(data))
            } catch {
                return .failure(.serverError("Invalid push test response."))
            }
        }
    }

    func discoverSpeakers(
        wsUrl: String,
        token: String?
    ) async -> Result<SpeakerDiscoverResponse, PushApiError> {
        let raw = await requestCandidates(
            wsUrl: wsUrl,
            endpointPath: "/api/speakers/discover",
            method: "GET",
            token: token,
            body: nil
        )
        return raw.flatMap { data in
            do {
                return .success(try PushAndSpeakersParser.decodeSpeakerDiscoverResponse(data))
            } catch {
                return .failure(.serverError("Invalid speaker discovery response."))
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
