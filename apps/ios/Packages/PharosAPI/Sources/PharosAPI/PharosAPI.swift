@_exported import PharosDemoData
@_exported import PharosNodeAPI
@_exported import PharosServerAPI
@_exported import PharosStreaming

import Foundation
import HTTPTypes
import OpenAPIRuntime

/// Shared auth middleware: injects Bearer token from a Keychain-backed provider.
/// Never logs the token value.
public struct BearerAuthMiddleware: ClientMiddleware {
    public var tokenProvider: @Sendable () -> String?

    public init(tokenProvider: @escaping @Sendable () -> String?) {
        self.tokenProvider = tokenProvider
    }

    public func intercept(
        _ request: HTTPRequest,
        body: HTTPBody?,
        baseURL: URL,
        operationID: String,
        next: @Sendable (HTTPRequest, HTTPBody?, URL) async throws -> (HTTPResponse, HTTPBody?)
    ) async throws -> (HTTPResponse, HTTPBody?) {
        var request = request
        if let token = tokenProvider(), !token.isEmpty {
            request.headerFields[.authorization] = "Bearer \(token)"
        }
        return try await next(request, body, baseURL)
    }
}
