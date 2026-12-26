import Foundation
import RedstartCore

/// Bridges UniFFI's synchronous `RedstartEventListener` callback from Rust background threads
/// onto an `AsyncStream<RedstartEvent>` consumed safely on `@MainActor`.
final class RedstartEventBridge: RedstartEventListener, @unchecked Sendable {
    private let continuation: AsyncStream<RedstartEvent>.Continuation
    let stream: AsyncStream<RedstartEvent>

    init() {
        var captured: AsyncStream<RedstartEvent>.Continuation!
        self.stream = AsyncStream<RedstartEvent>(bufferingPolicy: .unbounded) { continuation in
            captured = continuation
        }
        self.continuation = captured
    }

    func onEvent(event: RedstartEvent) {
        continuation.yield(event)
    }

    func finish() {
        continuation.finish()
    }
}
