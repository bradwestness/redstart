import Foundation
import UIKit

/// Supported server-side rasterized diagram kinds backed by `POST /api/render/svg`.
enum HostDiagramKind: String, Sendable {
    case mermaid
    case math

    var displayLabel: String {
        switch self {
        case .mermaid: "mermaid"
        case .math: "math"
        }
    }
}

/// Wire payload matching `redstart-server`'s `RenderSvgRequest` with `format: "png"`.
struct HostDiagramRenderPayload: Encodable, Equatable, Sendable {
    let kind: String
    let source: String
    let theme: String
    let maxWidth: Int?
    let format: String
    let background: String
    let scale: Float
    let padding: Int

    enum CodingKeys: String, CodingKey {
        case kind
        case source
        case theme
        case maxWidth = "max_width"
        case format
        case background
        case scale
        case padding
    }
}

/// Wrapper preserving strict Sendable safety for cached immutable `UIImage` values.
struct SendableDiagramImage: @unchecked Sendable {
    let image: UIImage
}

/// Injectable HTTP transport outcome for deterministic unit tests and live requests.
enum HostDiagramTransportResult: Sendable {
    case ok(Data)
    case unsupported
    case unauthorized
    case transientError
}

typealias HostDiagramTransport = @Sendable (
    _ endpointUrl: URL,
    _ token: String?,
    _ body: Data
) async -> HostDiagramTransportResult

/// Thread-safe shared in-flight diagram fetch supporting multiple concurrent waiters,
/// immediate per-caller cancellation, and automatic task cancellation when the last waiter leaves.
final class InFlightDiagramRequest: @unchecked Sendable {
    let id: UUID

    private let lock = NSLock()
    private let onAbandoned: @Sendable () -> Void
    private var task: Task<Void, Never>?
    private var waiters: [UUID: CheckedContinuation<SendableDiagramImage?, Never>] = [:]
    private var pendingRegistrations: Set<UUID> = []
    private var cancelledBeforeRegister: Set<UUID> = []
    private var finished = false
    private var finalResult: SendableDiagramImage?

    init(id: UUID, onAbandoned: @escaping @Sendable () -> Void) {
        self.id = id
        self.onAbandoned = onAbandoned
    }

    var waiterCount: Int {
        lock.lock()
        defer { lock.unlock() }
        return waiters.count + pendingRegistrations.count
    }

    func reserveWaiter() -> UUID? {
        lock.lock()
        defer { lock.unlock() }
        guard !finished else { return nil }
        let waiterId = UUID()
        pendingRegistrations.insert(waiterId)
        return waiterId
    }

    func attachTask(_ task: Task<Void, Never>) {
        let shouldCancel: Bool
        lock.lock()
        self.task = task
        shouldCancel = finished
        lock.unlock()
        if shouldCancel {
            task.cancel()
        }
    }

    func awaitResult(waiterId: UUID) async -> SendableDiagramImage? {
        await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                self.registerWaiter(waiterId, continuation: continuation)
            }
        } onCancel: {
            self.cancelWaiter(waiterId)
        }
    }

    func complete(with result: SendableDiagramImage?) {
        var toResume: [CheckedContinuation<SendableDiagramImage?, Never>] = []
        lock.lock()
        if !finished {
            finished = true
            finalResult = result
            toResume = Array(waiters.values)
            waiters.removeAll()
            pendingRegistrations.removeAll()
            cancelledBeforeRegister.removeAll()
            task = nil
        }
        lock.unlock()
        for continuation in toResume {
            continuation.resume(returning: result)
        }
    }

    func cancelAll() {
        var toResume: [CheckedContinuation<SendableDiagramImage?, Never>] = []
        var taskToCancel: Task<Void, Never>?
        lock.lock()
        if !finished {
            finished = true
            finalResult = nil
            toResume = Array(waiters.values)
            waiters.removeAll()
            pendingRegistrations.removeAll()
            cancelledBeforeRegister.removeAll()
            taskToCancel = task
            task = nil
        }
        lock.unlock()
        for continuation in toResume {
            continuation.resume(returning: nil)
        }
        taskToCancel?.cancel()
    }

    private func registerWaiter(
        _ waiterId: UUID,
        continuation: CheckedContinuation<SendableDiagramImage?, Never>
    ) {
        var immediateResult: SendableDiagramImage??
        var taskToCancel: Task<Void, Never>?
        var abandoned = false

        lock.lock()
        pendingRegistrations.remove(waiterId)
        if finished {
            immediateResult = .some(finalResult)
        } else if cancelledBeforeRegister.remove(waiterId) != nil {
            immediateResult = .some(nil)
            if waiters.isEmpty && pendingRegistrations.isEmpty {
                finished = true
                finalResult = nil
                taskToCancel = task
                task = nil
                abandoned = true
            }
        } else {
            waiters[waiterId] = continuation
        }
        lock.unlock()

        if let resolved = immediateResult {
            continuation.resume(returning: resolved)
        }
        taskToCancel?.cancel()
        if abandoned {
            onAbandoned()
        }
    }

    private func cancelWaiter(_ waiterId: UUID) {
        var continuationToResume: CheckedContinuation<SendableDiagramImage?, Never>?
        var taskToCancel: Task<Void, Never>?
        var abandoned = false

        lock.lock()
        if !finished {
            if let cont = waiters.removeValue(forKey: waiterId) {
                continuationToResume = cont
            } else if pendingRegistrations.remove(waiterId) != nil {
                cancelledBeforeRegister.insert(waiterId)
            }
            if waiters.isEmpty && pendingRegistrations.isEmpty {
                finished = true
                finalResult = nil
                taskToCancel = task
                task = nil
                abandoned = true
            }
        }
        lock.unlock()

        continuationToResume?.resume(returning: nil)
        taskToCancel?.cancel()
        if abandoned {
            onAbandoned()
        }
    }
}

/// Blocks all HTTP 3xx redirects so bearer tokens are never forwarded off-origin.
final class NoRedirectSessionDelegate: NSObject, URLSessionTaskDelegate, Sendable {
    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}
