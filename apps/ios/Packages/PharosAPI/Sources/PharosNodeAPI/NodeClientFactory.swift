import Foundation
import OpenAPIRuntime
import OpenAPIURLSession

/// Thin factory for the generated Node OpenAPI client.
public enum NodeClientFactory {
    public static func make(serverURL: URL, middlewares: [any ClientMiddleware] = []) throws -> Client {
        Client(
            serverURL: serverURL,
            configuration: .init(dateTranscoder: .iso8601),
            transport: URLSessionTransport(),
            middlewares: middlewares
        )
    }
}
