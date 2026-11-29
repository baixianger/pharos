import Foundation
import PharosDemoData
import PharosStreaming

/// CLT-friendly smoke checks (this Mac has no Xcode/XCTest).
@main
enum PharosAPISmoke {
    static func main() async {
        var failures = 0

        do {
            let repo = DemoDataRepository()
            let channels = try await repo.listChannels()
            precondition(!channels.isEmpty, "expected seeded channels")
            let sessions = try await repo.listSessions()
            precondition(sessions.count == 2, "expected 2 sessions")
            precondition(abs(sessions[0].contextFill - 0.42) < 0.001, "context fill")
            let machines = try await repo.listMachines()
            precondition(machines.count == 2, "expected 2 machines")
            let before = try await repo.listApprovals()
            precondition(before.count == 1, "expected one approval")
            try await repo.decideApproval(id: before[0].id, approve: true)
            let after = try await repo.listApprovals()
            precondition(after.isEmpty, "approval should be removed")
            print("ok: DemoDataRepository")
        } catch {
            failures += 1
            print("fail: DemoDataRepository \(error)")
        }

        do {
            let transport = NullStreamingTransport()
            let endpoint = StreamingEndpoint(
                url: URL(string: "https://example.invalid/events")!,
                kind: .webSocket
            )
            var count = 0
            for try await _ in transport.connect(endpoint) {
                count += 1
            }
            precondition(count == 0, "null transport should emit nothing")
            print("ok: NullStreamingTransport")
        } catch {
            failures += 1
            print("fail: NullStreamingTransport \(error)")
        }

        if failures > 0 {
            fputs("PharosAPISmoke failed with \(failures) error(s)\n", stderr)
            exit(1)
        }
        print("PharosAPISmoke passed")
    }
}
