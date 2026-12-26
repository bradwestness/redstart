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

/// Formats `RedstartError` and generic Swift errors into concise user-facing text.
enum RedstartErrorFormatter {
    static func describe(_ error: Error) -> String {
        if let coreError = error as? RedstartError {
            switch coreError {
            case .InvalidUrl(let reason):
                return reason.isEmpty ? "Invalid server URL." : reason
            case .NotConnected:
                return "Not connected to host."
            case .ConnectionFailed(let reason):
                return reason.isEmpty ? "Connection failed." : reason
            case .RequestFailed(let reason):
                return reason.isEmpty ? "Request failed." : reason
            }
        }
        return error.localizedDescription
    }
}

/// Pure policy deciding when a failed `/api/fleet/launch` call may safely fall back to
/// direct WebSocket `session/new` on the currently connected local host and agent.
enum SessionLaunchPolicy {
    static func shouldFallbackToLocalNewSession(
        isSelfHost: Bool,
        requestedHostId: String?,
        currentServerHostId: String?,
        requestedAgentId: String?,
        activeAgentId: String?,
        error: Error
    ) -> Bool {
        guard isSelfHost else { return false }
        if let reqHost = requestedHostId?.trimmingCharacters(in: .whitespacesAndNewlines),
           !reqHost.isEmpty,
           let curHost = currentServerHostId?.trimmingCharacters(in: .whitespacesAndNewlines),
           !curHost.isEmpty,
           reqHost != curHost {
            return false
        }
        if let reqAgent = requestedAgentId?.trimmingCharacters(in: .whitespacesAndNewlines),
           !reqAgent.isEmpty,
           let curAgent = activeAgentId?.trimmingCharacters(in: .whitespacesAndNewlines),
           !curAgent.isEmpty,
           reqAgent != curAgent {
            return false
        }
        guard let coreError = error as? RedstartError,
              case .RequestFailed(let reason) = coreError
        else {
            return false
        }
        let lower = reason.lowercased()
        return lower.contains("404")
            || lower.contains("405")
            || lower.contains("501")
            || lower.contains("not found")
    }
}
