import Foundation
import PharosClientKit

/// Native-model tests replace only URL loading; SDK decoding and VM state stay real.
final class ChatTestURLProtocol: URLProtocol, @unchecked Sendable {
    typealias Handler = @Sendable (URLRequest, ChatTestURLProtocol) -> Void
    private static let lock = NSLock()
    nonisolated(unsafe) private static var handler: Handler?
    nonisolated(unsafe) private static var count = 0
    static func install(_ value: @escaping Handler) { lock.lock(); defer { lock.unlock() }; handler = value; count = 0 }
    static var requestCount: Int { lock.lock(); defer { lock.unlock() }; return count }
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        Self.lock.lock(); let handler = Self.handler; Self.count += 1; Self.lock.unlock()
        guard let handler else { client?.urlProtocol(self, didFailWithError: URLError(.badURL)); return }
        handler(request, self)
    }
    override func stopLoading() {}
    func respond(_ data: Data, status: Int = 200) {
        client?.urlProtocol(self, didReceive: HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1", headerFields: ["Content-Type":"application/json"])!, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: data)
        client?.urlProtocolDidFinishLoading(self)
    }
}

final class ChatRequestGate: @unchecked Sendable {
    private let lock = NSLock()
    private var pending: ChatTestURLProtocol?
    func hold(_ value: ChatTestURLProtocol) { lock.lock(); defer { lock.unlock() }; pending = value }
    var reached: Bool { lock.lock(); defer { lock.unlock() }; return pending != nil }
    func release(_ data: Data, status: Int = 200) {
        lock.lock(); let value = pending; pending = nil; lock.unlock()
        value?.respond(data, status: status)
    }
    func waitUntilReached() async throws {
        let deadline = ContinuousClock.now + .seconds(3)
        while !reached {
            guard ContinuousClock.now < deadline else { throw PharosClientError.operationFailed("Native test request did not reach the URL loading seam") }
            try await Task.sleep(for: .milliseconds(1))
        }
    }
}

func nativeChatHTTPClient(_ handler: @escaping ChatTestURLProtocol.Handler) -> HttpPharosClientService {
    ChatTestURLProtocol.install(handler)
    let config = URLSessionConfiguration.ephemeral
    config.protocolClasses = [ChatTestURLProtocol.self]
    config.timeoutIntervalForRequest = 5
    return HttpPharosClientService(configuration: .init(baseURL: URL(string: "http://native-chat-fixture.invalid")!), session: URLSession(configuration: config))
}
