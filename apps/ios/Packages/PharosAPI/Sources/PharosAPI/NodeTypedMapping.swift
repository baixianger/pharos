import Foundation
import PharosDemoData
import PharosNodeAPI

/// Maps generated Node OpenAPI types into UI models.
/// Prefer these converters over hand-written wire DTOs for typed ops.
public enum NodeTypedMapping {
    public static func session(
        _ summary: PharosNodeAPI.Components.Schemas.SessionSummary,
        contextPercent: Int? = nil
    ) -> DemoSession {
        let fill = contextPercent.map { Double($0) / 100.0 } ?? 0
        return DemoSession(
            id: summary.sessionId,
            title: summary.title.isEmpty ? (summary.latestMessagePreview ?? summary.sessionId) : summary.title,
            agentName: summary.agentType,
            status: mapStatus(summary.status),
            contextFill: fill
        )
    }

    public static func machine(_ host: PharosNodeAPI.Components.Schemas.HostDescriptor) -> DemoMachine {
        DemoMachine(
            id: host.hostId,
            displayName: host.displayName,
            reachable: host.reachable,
            platform: host.platform,
            hostname: host.hostname
        )
    }

    public static func approval(_ item: PharosNodeAPI.Components.Schemas.PendingApprovalItem) -> DemoApproval {
        DemoApproval(
            id: item.approvalId,
            sessionId: item.sessionId,
            summary: "Approval \(item.approvalId)",
            detail: "Session \(item.sessionId) · \(item.state.rawValue)"
        )
    }

    public static func contextFill(from status: PharosNodeAPI.Components.Schemas.AgentStatusResponse) -> Double? {
        guard let percent = status.contextPercent else { return nil }
        return Double(percent) / 100.0
    }

    private static func mapStatus(
        _ status: PharosNodeAPI.Components.Schemas.SessionActivityStatus
    ) -> DemoSessionStatus {
        switch status {
        case .idle: .idle
        case .working: .running
        case .needsHuman: .needsHuman
        case .stopped, .unknown: .offline
        }
    }
}
