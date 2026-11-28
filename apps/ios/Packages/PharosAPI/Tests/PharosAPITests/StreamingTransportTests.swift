import PharosStreaming
import XCTest

final class StreamingTransportTests: XCTestCase {
    func testNullTransportFinishesImmediately() async throws {
        let transport = NullStreamingTransport()
        let endpoint = StreamingEndpoint(
            url: URL(string: "https://example.invalid/events")!,
            kind: .webSocket
        )
        var count = 0
        for try await _ in transport.connect(endpoint) {
            count += 1
        }
        XCTAssertEqual(count, 0)
    }
}
