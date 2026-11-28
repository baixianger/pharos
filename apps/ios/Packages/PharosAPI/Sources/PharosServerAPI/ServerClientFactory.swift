import Foundation
import OpenAPIRuntime
import OpenAPIURLSession

/// Thin factory for the generated Server OpenAPI client.
public enum ServerClientFactory {
    public static func make(serverURL: URL, middlewares: [any ClientMiddleware] = []) throws -> Client {
        Client(
            serverURL: serverURL,
            configuration: .init(dateTranscoder: .iso8601),
            transport: URLSessionTransport(),
            middlewares: middlewares
        )
    }
}
