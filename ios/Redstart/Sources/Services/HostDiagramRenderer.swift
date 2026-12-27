import CryptoKit
import Foundation
import ImageIO
import RedstartCore
import UIKit

/// Fetches high-DPI PNG renders of Mermaid diagrams and LaTeX math blocks from the connected
/// Redstart host (`POST /api/render/svg` with `format: "png"`), with bounded streaming,
/// pre-decode PNG dimension validation, negative caching for unsupported syntax, generation-fenced
/// cache invalidation, and cancellable concurrent in-flight deduplication.
actor HostDiagramRenderer {
    static let shared = HostDiagramRenderer()

    static let maxSourceBytes = 32 * 1024
    static let maxResponseBytes = 4 * 1024 * 1024
    static let maxImageDimension = 4096
    static let maxImagePixels = 16 * 1024 * 1024
    static let defaultRenderScale: Float = 2.0
    static let defaultPadding = 12
    private static let maxNegativeEntries = 128

    private let imageCache: NSCache<NSString, UIImage> = {
        let cache = NSCache<NSString, UIImage>()
        cache.countLimit = 64
        cache.totalCostLimit = 16 * 1024 * 1024
        return cache
    }()

    private var negativeCache: Set<String> = []
    private var negativeOrder: [String] = []
    private var inFlight: [String: InFlightDiagramRequest] = [:]
    private var cacheGeneration: UInt64 = 0
    private let transport: HostDiagramTransport

    init(transport: HostDiagramTransport? = nil) {
        self.transport = transport ?? Self.liveTransport
    }

    static func bucketMaxWidth(_ width: Int?) -> Int? {
        guard let width, width > 0 else { return nil }
        let clamped = min(max(width, 240), 2000)
        return ((clamped + 40) / 80) * 80
    }

    static func tokenFingerprint(_ token: String?) -> String {
        guard let token, !token.isEmpty else { return "none" }
        let digest = SHA256.hash(data: Data(token.utf8))
        return digest.prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    static func cacheKey(
        wsUrl: String,
        token: String? = nil,
        kind: HostDiagramKind,
        source: String,
        isDark: Bool,
        maxWidth: Int?
    ) -> String {
        let digest = SHA256.hash(data: Data(source.utf8))
        let hex = digest.map { String(format: "%02x", $0) }.joined()
        let bucket = kind == .mermaid ? (bucketMaxWidth(maxWidth) ?? 0) : 0
        let tokenHash = tokenFingerprint(token)
        return "\(wsUrl)|\(tokenHash)|\(kind.rawValue)|\(isDark ? "dark" : "light")|\(bucket)|\(hex)"
    }

    static func makePayload(
        kind: HostDiagramKind,
        source: String,
        isDark: Bool,
        maxWidth: Int?
    ) -> HostDiagramRenderPayload {
        HostDiagramRenderPayload(
            kind: kind.rawValue,
            source: source,
            theme: isDark ? "dark" : "light",
            maxWidth: kind == .mermaid ? bucketMaxWidth(maxWidth) : nil,
            format: "png",
            background: "transparent",
            scale: defaultRenderScale,
            padding: defaultPadding
        )
    }

    /// Validates image header pixel dimensions before decoding to defend against decompression bombs
    /// and computes an overflow-safe RGBA pixel byte cost.
    static func decodeSafeImage(
        data: Data,
        scale: CGFloat
    ) -> (image: UIImage, pixelCost: Int)? {
        guard !data.isEmpty, data.count <= maxResponseBytes else { return nil }
        let probeOptions = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithData(data as CFData, probeOptions),
              let props = CGImageSourceCopyPropertiesAtIndex(source, 0, probeOptions) as? [CFString: Any],
              let width = (props[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
              let height = (props[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue,
              width > 0,
              height > 0,
              width <= maxImageDimension,
              height <= maxImageDimension
        else {
            return nil
        }

        let (headerPixels, headerOverflow) = width.multipliedReportingOverflow(by: height)
        guard !headerOverflow, headerPixels <= maxImagePixels else { return nil }

        let decodeOptions = [kCGImageSourceShouldCacheImmediately: false] as CFDictionary
        guard let cgImage = CGImageSourceCreateImageAtIndex(source, 0, decodeOptions),
              cgImage.width > 0,
              cgImage.height > 0,
              cgImage.width <= maxImageDimension,
              cgImage.height <= maxImageDimension
        else {
            return nil
        }

        let (decodedPixels, decodeOverflow) = cgImage.width.multipliedReportingOverflow(by: cgImage.height)
        guard !decodeOverflow, decodedPixels <= maxImagePixels else { return nil }

        let (rgbaBytes, costOverflow) = decodedPixels.multipliedReportingOverflow(by: 4)
        let pixelCost = costOverflow ? Int.max : rgbaBytes
        let image = UIImage(cgImage: cgImage, scale: scale, orientation: .up)
        return (image, pixelCost)
    }

    func render(
        wsUrl: String,
        token: String?,
        kind: HostDiagramKind,
        source: String,
        isDark: Bool,
        maxWidth: Int? = nil
    ) async -> SendableDiagramImage? {
        if Task.isCancelled { return nil }
        let trimmedWs = wsUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedSrc = source.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedWs.isEmpty,
              !trimmedSrc.isEmpty,
              source.utf8.count <= Self.maxSourceBytes
        else {
            return nil
        }

        let key = Self.cacheKey(
            wsUrl: trimmedWs,
            token: token,
            kind: kind,
            source: source,
            isDark: isDark,
            maxWidth: maxWidth
        )

        if let cached = imageCache.object(forKey: key as NSString) {
            return SendableDiagramImage(image: cached)
        }
        if negativeCache.contains(key) {
            return nil
        }
        if let existing = inFlight[key], let waiterId = existing.reserveWaiter() {
            return await existing.awaitResult(waiterId: waiterId)
        }

        let payload = Self.makePayload(kind: kind, source: source, isDark: isDark, maxWidth: maxWidth)
        guard let body = try? JSONEncoder().encode(payload) else {
            return nil
        }
        let endpoints = candidateHttpEndpoints(wsUrl: trimmedWs, endpointPath: "/api/render/svg")
            .compactMap(URL.init(string:))
        guard !endpoints.isEmpty else {
            return nil
        }

        let generation = cacheGeneration
        let requestId = UUID()
        let request = InFlightDiagramRequest(id: requestId) { [weak self] in
            Task {
                await self?.evictInFlight(key: key, requestId: requestId)
            }
        }
        guard let waiterId = request.reserveWaiter() else {
            return nil
        }
        inFlight[key] = request

        let transportFn = transport
        let task = Task<Void, Never> {
            for endpoint in endpoints {
                if Task.isCancelled { break }
                let outcome = await transportFn(endpoint, token, body)
                if Task.isCancelled { break }
                switch outcome {
                case .ok(let data):
                    guard let decoded = Self.decodeSafeImage(
                        data: data,
                        scale: CGFloat(Self.defaultRenderScale)
                    ) else {
                        await self.recordUnsupported(key: key, generation: generation)
                        await self.finishInFlight(key: key, request: request, result: nil)
                        return
                    }
                    let wrapped = SendableDiagramImage(image: decoded.image)
                    await self.recordImage(
                        wrapped,
                        cost: max(data.count, decoded.pixelCost),
                        key: key,
                        generation: generation
                    )
                    await self.finishInFlight(key: key, request: request, result: wrapped)
                    return
                case .unsupported:
                    await self.recordUnsupported(key: key, generation: generation)
                    await self.finishInFlight(key: key, request: request, result: nil)
                    return
                case .unauthorized, .transientError:
                    continue
                }
            }
            await self.finishInFlight(key: key, request: request, result: nil)
        }
        request.attachTask(task)

        return await request.awaitResult(waiterId: waiterId)
    }

    func clearCache() {
        cacheGeneration &+= 1
        imageCache.removeAllObjects()
        negativeCache.removeAll()
        negativeOrder.removeAll()
        let active = Array(inFlight.values)
        inFlight.removeAll()
        for request in active {
            request.cancelAll()
        }
    }

    func activeWaiterCount() -> Int {
        inFlight.values.reduce(0) { $0 + $1.waiterCount }
    }

    private func evictInFlight(key: String, requestId: UUID) {
        if inFlight[key]?.id == requestId {
            inFlight.removeValue(forKey: key)
        }
    }

    private func finishInFlight(
        key: String,
        request: InFlightDiagramRequest,
        result: SendableDiagramImage?
    ) {
        if inFlight[key]?.id == request.id {
            inFlight.removeValue(forKey: key)
        }
        request.complete(with: result)
    }

    private func recordImage(
        _ wrapped: SendableDiagramImage,
        cost: Int,
        key: String,
        generation: UInt64
    ) {
        guard generation == cacheGeneration else { return }
        imageCache.setObject(wrapped.image, forKey: key as NSString, cost: max(1, cost))
    }

    private func recordUnsupported(key: String, generation: UInt64) {
        guard generation == cacheGeneration else { return }
        guard negativeCache.insert(key).inserted else { return }
        negativeOrder.append(key)
        if negativeOrder.count > Self.maxNegativeEntries {
            let evicted = negativeOrder.removeFirst()
            negativeCache.remove(evicted)
        }
    }

    // MARK: - Live Non-Redirecting Transport

    private static let nonRedirectingSession: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 6.0
        config.timeoutIntervalForResource = 10.0
        config.waitsForConnectivity = false
        config.httpShouldSetCookies = false
        config.urlCache = nil
        return URLSession(configuration: config, delegate: NoRedirectSessionDelegate(), delegateQueue: nil)
    }()

    private static let liveTransport: HostDiagramTransport = { endpointUrl, token, body in
        if Task.isCancelled { return .transientError }

        var request = URLRequest(url: endpointUrl)
        request.httpMethod = "POST"
        request.httpBody = body
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("image/png", forHTTPHeaderField: "Accept")
        if let token, !token.isEmpty {
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }

        do {
            let (bytes, response) = try await nonRedirectingSession.bytes(for: request)
            guard let http = response as? HTTPURLResponse else {
                bytes.task.cancel()
                return .transientError
            }
            if http.statusCode == 401 || http.statusCode == 403 {
                bytes.task.cancel()
                return .unauthorized
            }
            if [400, 413, 422].contains(http.statusCode) {
                bytes.task.cancel()
                return .unsupported
            }
            guard (200...299).contains(http.statusCode) else {
                bytes.task.cancel()
                return .transientError
            }
            let contentType = http.value(forHTTPHeaderField: "Content-Type")?.lowercased() ?? ""
            guard contentType.hasPrefix("image/png") else {
                bytes.task.cancel()
                return .unsupported
            }
            if http.expectedContentLength > Int64(maxResponseBytes) {
                bytes.task.cancel()
                return .unsupported
            }

            var data = Data()
            if http.expectedContentLength > 0 {
                let capacity = Int(min(http.expectedContentLength, Int64(maxResponseBytes)))
                data.reserveCapacity(capacity)
            }
            for try await byte in bytes {
                if Task.isCancelled {
                    bytes.task.cancel()
                    return .transientError
                }
                if data.count >= maxResponseBytes {
                    bytes.task.cancel()
                    return .unsupported
                }
                data.append(byte)
            }
            guard !data.isEmpty else {
                return .unsupported
            }
            return .ok(data)
        } catch {
            return .transientError
        }
    }
}
