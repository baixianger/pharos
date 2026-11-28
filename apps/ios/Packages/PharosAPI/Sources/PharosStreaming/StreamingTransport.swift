import Foundation

/// Isolated transport for endpoints the OpenAPI generator cannot express well
/// (Server SSE `streamNodeOperation`, Node `eventsWebSocket`, surface/terminal streams).
///
/// See `docs/ios/plan.md` § Streaming. Prefer generated types for event *payloads*
/// once those schemas exist in the OpenAPI components; this layer only owns bytes I/O.
public enum StreamingKind: Sendable, Equatable {
    case serverSentEvents
    case webSocket
}

public struct StreamingEndpoint: Sendable, Equatable {
    public var url: URL
    public var kind: StreamingKind
    public var headers: [String: String]

    public init(url: URL, kind: StreamingKind, headers: [String: String] = [:]) {
        self.url = url
        self.kind = kind
        self.headers = headers
    }
}

public enum StreamingError: Error, Sendable, Equatable {
    case unsupported(StreamingKind)
    case closed
    case transport(String)
}

/// Async byte/event source. Concrete SSE/WS implementations land in later commits;
/// v1 UI uses DemoData until live hosts + typed event schemas are available.
public protocol StreamingTransport: Sendable {
    func connect(_ endpoint: StreamingEndpoint) -> AsyncThrowingStream<Data, Error>
}

/// No-op transport used in unit tests and DemoData mode.
public struct NullStreamingTransport: StreamingTransport {
    public init() {}

    public func connect(_ endpoint: StreamingEndpoint) -> AsyncThrowingStream<Data, Error> {
        AsyncThrowingStream { continuation in
            continuation.finish()
        }
    }
}
