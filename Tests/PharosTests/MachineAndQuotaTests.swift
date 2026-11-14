import Foundation
import XCTest
import PharosClientKit
@testable import Pharos

final class MachineAndQuotaTests: XCTestCase {
    func testQuotaThresholdLevelBuckets() {
        XCTAssertEqual(QuotaThresholdLevel.from(percent: 0), .ok)
        XCTAssertEqual(QuotaThresholdLevel.from(percent: 59.9), .ok)
        XCTAssertEqual(QuotaThresholdLevel.from(percent: 60), .warning)
        XCTAssertEqual(QuotaThresholdLevel.from(percent: 84.9), .warning)
        XCTAssertEqual(QuotaThresholdLevel.from(percent: 85), .critical)
        XCTAssertEqual(QuotaThresholdLevel.from(percent: 100), .critical)
    }

    func testCompactQuotaResetFormatting() {
        let now = Date(timeIntervalSince1970: 1_700_000_000)
        XCTAssertEqual(compactQuotaReset(nil, now: now), "")
        XCTAssertEqual(compactQuotaReset(now.addingTimeInterval(-5), now: now), "")
        XCTAssertEqual(compactQuotaReset(now.addingTimeInterval(30), now: now), "01m")
        XCTAssertEqual(compactQuotaReset(now.addingTimeInterval(5 * 60), now: now), "05m")
        XCTAssertEqual(compactQuotaReset(now.addingTimeInterval(3 * 3_600), now: now), "03h")
        XCTAssertEqual(compactQuotaReset(now.addingTimeInterval(2 * 86_400), now: now), "02d")
    }

    func testQuotaSnapshotStoreRoundTripInTempDirectory() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("pharos-quota-test-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }
        let fileURL = tempDir.appendingPathComponent("quota-snapshot.json", isDirectory: false)

        let updatedAt = Date(timeIntervalSince1970: 1_700_000_000)
        let resetAt = updatedAt.addingTimeInterval(7_200)
        let snapshot = QuotaSnapshot(
            machineId: "local",
            displayName: "Studio",
            updatedAt: updatedAt,
            providers: [
                QuotaProvider(
                    id: "codex",
                    name: "Codex",
                    accountLabel: "work@example.com",
                    plan: "Plus",
                    windows: [
                        QuotaWindow(label: "5h", group: nil, usedPercent: 42, resetsAt: resetAt),
                    ],
                    sessionCount: 4,
                    tokensUsed: 12_345,
                    error: nil
                ),
                QuotaProvider(
                    id: "claude",
                    name: "Claude",
                    windows: []
                ),
            ]
        )

        try QuotaSnapshotStore.save(snapshot, to: fileURL)
        let loaded = try XCTUnwrap(QuotaSnapshotStore.load(from: fileURL))
        XCTAssertEqual(loaded.machineId, "local")
        XCTAssertEqual(loaded.displayName, "Studio")
        XCTAssertEqual(loaded.updatedAt.timeIntervalSince1970, updatedAt.timeIntervalSince1970, accuracy: 1.0)
        XCTAssertEqual(loaded.connectedProviders.map(\.id), ["codex"])
        XCTAssertEqual(loaded.providers.first?.hottest?.title, "5h")
        XCTAssertEqual(loaded.providers.first?.hottest?.usedPercent, 42)
        XCTAssertEqual(loaded.providers.first?.hottest?.fraction ?? 0, 0.42, accuracy: 0.001)
    }

    func testMachineUsageSnapshotConvertsToQuotaSnapshot() {
        let usage = ClientMachineUsageSnapshot(
            machineId: "gpu-box",
            displayName: "GPU Box",
            reachable: true,
            updatedAt: "2026-11-14T22:00:00.123Z",
            providers: [
                ClientMachineProviderUsage(
                    id: "antigravity",
                    name: "Antigravity",
                    accountLabel: "pai@example.com",
                    plan: "Pro",
                    installed: true,
                    loggedIn: true,
                    status: "connected",
                    windows: [
                        ClientMachineUsageWindow(
                            label: "Week",
                            group: "Gemini",
                            usedPercent: 88,
                            resetsAt: "2026-11-16T22:00:00Z"
                        ),
                    ],
                    sessionCount: 2,
                    tokensUsed: 9_000,
                    error: nil
                ),
            ]
        )

        let quota = usage.asQuotaSnapshot()
        XCTAssertEqual(quota.machineId, "gpu-box")
        XCTAssertEqual(quota.displayName, "GPU Box")
        XCTAssertEqual(quota.connectedProviders.count, 1)
        let window = quota.connectedProviders.first?.hottest
        XCTAssertEqual(window?.title, "Gemini · Week")
        XCTAssertEqual(window?.level, .critical)
        XCTAssertNotNil(window?.resetsAt)
    }

    func testWorkspaceProjectSessionPreservesProvenanceAndResumeCommand() throws {
        let summary = ClientSessionSummary(
            sessionId: "discovered:claude:abc123",
            machineId: "local",
            agentType: "claude",
            workspacePath: "/Users/pai/code/pharos",
            title: "Historical Claude run",
            status: .stopped,
            avatarSeed: "abc123",
            provenance: "discovered",
            nativeId: "abc123",
            resumeCommand: "claude --resume abc123"
        )
        let projected = WorkspaceWebState.ProjectSession(summary)
        let data = try JSONEncoder().encode(projected)
        let decoded = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(decoded["provenance"] as? String, "discovered")
        XCTAssertEqual(decoded["nativeId"] as? String, "abc123")
        XCTAssertEqual(decoded["resumeCommand"] as? String, "claude --resume abc123")
        XCTAssertEqual(decoded["workspacePath"] as? String, "/Users/pai/code/pharos")
    }
}
