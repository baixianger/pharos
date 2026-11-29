import PharosDemoData
import SwiftUI

/// Session transcript renderer adapted from dsh-ios `MessageBubble` /
/// `ActivityGroupCard` / `ReasoningDisclosure` (MIT © 2026 ImPai) to Pharos
/// `NodeReceiptTurnPart` shapes (`userText`/`text`/`reasoning`/`toolCall`/`usage`).
struct SessionTranscriptView: View {
    let turns: [DemoSessionTurn]
    var isStreaming: Bool

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                ForEach(turns) { turn in
                    SessionTurnBlock(turn: turn)
                }
                if isStreaming {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(String(localized: "session.streaming"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel(String(localized: "session.streaming"))
                }
            }
            .padding(16)
        }
    }
}

struct SessionTurnBlock: View {
    let turn: DemoSessionTurn

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(turn.parts) { part in
                switch part.kind {
                case .userText:
                    DirectMessageBubble(
                        message: DemoChatMessage(
                            id: part.id,
                            conversationId: turn.id,
                            senderName: "You",
                            text: part.text ?? "",
                            isFromCurrentUser: true
                        )
                    )
                case .text:
                    Text(part.text ?? "")
                        .font(.body)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .textSelection(.enabled)
                        .accessibilityLabel(part.text ?? "")
                case .reasoning:
                    ReasoningDisclosure(text: part.text ?? "", summary: part.summary)
                case .toolCall:
                    ToolCallCard(part: part)
                case .usage:
                    if let usage = part.usageLabel {
                        Text(usage)
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                    }
                case .error:
                    Text(part.text ?? String(localized: "session.turnError"))
                        .font(.footnote)
                        .foregroundStyle(.red)
                }
            }
        }
    }
}

/// Collapsible reasoning — mirrors dsh-ios `ReasoningDisclosure`.
struct ReasoningDisclosure: View {
    let text: String
    var summary: String?
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.easeInOut(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "brain")
                        .font(.subheadline)
                        .frame(width: 18)
                    Text(summary?.isEmpty == false ? summary! : String(localized: "session.reasoning"))
                        .font(.subheadline)
                        .lineLimit(1)
                    Spacer()
                    Image(systemName: "chevron.right")
                        .font(.caption2)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                }
                .foregroundStyle(.secondary)
                .frame(minHeight: 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "session.reasoning"))
            .accessibilityValue(expanded ? String(localized: "common.expanded") : String(localized: "common.collapsed"))

            if expanded {
                Text(text)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .padding(.top, 6)
                    .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
    }
}

struct ToolCallCard: View {
    let part: DemoTurnPart
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.easeInOut(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: toolIcon)
                        .font(.subheadline)
                        .frame(width: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(part.toolName ?? "tool")
                            .font(.subheadline.weight(.medium))
                        Text(statusLabel)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Image(systemName: "chevron.right")
                        .font(.caption2)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                }
                .foregroundStyle(.primary)
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(part.toolName ?? "tool"). \(statusLabel)")

            if expanded {
                VStack(alignment: .leading, spacing: 8) {
                    if let input = part.toolInput, !input.isEmpty {
                        labeledBlock(String(localized: "session.tool.input"), input)
                    }
                    if let output = part.toolOutput, !output.isEmpty {
                        labeledBlock(String(localized: "session.tool.output"), output)
                    }
                    if let error = part.toolError, !error.isEmpty {
                        labeledBlock(String(localized: "session.tool.error"), error)
                            .foregroundStyle(.red)
                    }
                }
                .padding(.top, 8)
                .transition(.opacity)
            }
        }
        .padding(10)
        .background(Color(uiColor: .tertiarySystemBackground), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private var toolIcon: String {
        let name = (part.toolName ?? "").lowercased()
        if name.contains("read") { return "book" }
        if name.contains("edit") || name.contains("write") || name.contains("patch") { return "pencil" }
        if name.contains("search") || name.contains("grep") { return "magnifyingglass" }
        if name.contains("shell") || name.contains("exec") || name.contains("bash") { return "terminal" }
        return "wrench.and.screwdriver"
    }

    private var statusLabel: String {
        switch part.toolStatus {
        case .preparing: String(localized: "session.tool.preparing")
        case .running: String(localized: "session.tool.running")
        case .completed: String(localized: "session.tool.completed")
        case .failed: String(localized: "session.tool.failed")
        case .interrupted: String(localized: "session.tool.interrupted")
        case .none: ""
        }
    }

    private func labeledBlock(_ title: String, _ body: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .font(.caption2.weight(.semibold))
                .foregroundStyle(.secondary)
            Text(body)
                .font(.caption.monospaced())
                .textSelection(.enabled)
        }
    }
}
