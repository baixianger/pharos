import PharosDemoData
import SwiftUI

/// Session transcript renderer adapted from dsh-ios `MessageBubble` /
/// `ActivityGroupCard` / `ReasoningDisclosure` / `ToolCallCard` (MIT © 2026 ImPai)
/// to Pharos `NodeReceiptTurnPart` shapes — **not** Slack chrome.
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
                    HStack(spacing: 6) {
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
            // Fold consecutive reasoning + toolCall parts into one ActivityGroupCard
            // (dsh-ios pattern), then render remaining parts in order.
            let segments = SessionTurnFold.segments(turn.parts)
            ForEach(Array(segments.enumerated()), id: \.offset) { _, segment in
                switch segment {
                case .userText(let part):
                    SessionUserBubble(text: part.text ?? "")
                case .assistantText(let part):
                    SessionAssistantBlock(text: part.text ?? "", isStreaming: false)
                case .activity(let reasoning, let tools):
                    ActivityGroupCard(reasoning: reasoning, tools: tools)
                case .usage(let label):
                    Text(label)
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                case .error(let text):
                    Text(text)
                        .font(.footnote)
                        .foregroundStyle(.red)
                }
            }
        }
    }
}

private enum SessionTurnSegment {
    case userText(DemoTurnPart)
    case assistantText(DemoTurnPart)
    case activity(reasoning: String?, tools: [DemoTurnPart])
    case usage(String)
    case error(String)
}

private enum SessionTurnFold {
    static func segments(_ parts: [DemoTurnPart]) -> [SessionTurnSegment] {
        var result: [SessionTurnSegment] = []
        var pendingReasoning: String?
        var pendingTools: [DemoTurnPart] = []

        func flushActivity() {
            guard pendingReasoning != nil || !pendingTools.isEmpty else { return }
            result.append(.activity(reasoning: pendingReasoning, tools: pendingTools))
            pendingReasoning = nil
            pendingTools = []
        }

        for part in parts {
            switch part.kind {
            case .userText:
                flushActivity()
                result.append(.userText(part))
            case .text:
                flushActivity()
                result.append(.assistantText(part))
            case .reasoning:
                if pendingReasoning == nil {
                    pendingReasoning = part.text
                } else if let text = part.text {
                    pendingReasoning = (pendingReasoning ?? "") + "\n" + text
                }
            case .toolCall:
                pendingTools.append(part)
            case .usage:
                flushActivity()
                if let label = part.usageLabel {
                    result.append(.usage(label))
                }
            case .error:
                flushActivity()
                result.append(.error(part.text ?? String(localized: "session.turnError")))
            }
        }
        flushActivity()
        return result
    }
}

/// dsh-ios user bubble — light surface, right-aligned, no sender caption.
struct SessionUserBubble: View {
    let text: String

    var body: some View {
        HStack {
            Spacer(minLength: 48)
            Text(text)
                .font(.body)
                .foregroundStyle(.primary)
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
                .background(
                    Color.phSurfacePrimary,
                    in: RoundedRectangle(cornerRadius: 18, style: .continuous)
                )
                .frame(maxWidth: 300, alignment: .trailing)
                .accessibilityLabel(text)
        }
    }
}

/// dsh-ios assistant block — full-width plain/markdown text, no bubble.
struct SessionAssistantBlock: View {
    let text: String
    var isStreaming: Bool

    var body: some View {
        Group {
            if text.isEmpty, isStreaming {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text(String(localized: "session.streaming"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            } else if isStreaming {
                Text(text)
                    .font(.body)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                MarkdownContentView(markdown: text)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityLabel(text.isEmpty ? String(localized: "session.streaming") : text)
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
                withAnimation(.easeInOut(duration: 0.16)) { expanded.toggle() }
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
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.leading, 24)
                    .padding(.bottom, 8)
                    .transition(.opacity)
            }
        }
    }
}

struct ToolCallCard: View {
    let part: DemoTurnPart
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                withAnimation { expanded.toggle() }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: toolIcon)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(width: 16)
                    Text(part.toolName ?? "tool")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                    Text(statusLabel)
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                    Spacer()
                    Image(systemName: "chevron.right")
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(part.toolName ?? "tool"). \(statusLabel)")
            .accessibilityValue(expanded ? String(localized: "common.expanded") : String(localized: "common.collapsed"))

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
                .padding(.leading, 22)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
    }

    private var toolIcon: String {
        let name = (part.toolName ?? "").lowercased()
        if name.contains("read") { return "book" }
        if name.contains("edit") || name.contains("write") || name.contains("patch") { return "doc.badge.gearshape" }
        if name.contains("search") || name.contains("grep") { return "magnifyingglass" }
        if name.contains("shell") || name.contains("exec") || name.contains("bash") || name.contains("terminal") {
            return "terminal"
        }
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
                .foregroundStyle(.secondary)
        }
    }
}

/// dsh-ios `ActivityGroupCard` — compact summary of reasoning + tool calls.
struct ActivityGroupCard: View {
    let reasoning: String?
    let tools: [DemoTurnPart]
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.easeInOut(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: summaryIcon)
                        .font(.subheadline)
                        .frame(width: 18)
                    Text(summary)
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
            .accessibilityLabel(summary)
            .accessibilityValue(expanded ? String(localized: "common.expanded") : String(localized: "common.collapsed"))

            if expanded {
                VStack(alignment: .leading, spacing: 0) {
                    if let reasoning, !reasoning.isEmpty {
                        ReasoningDisclosure(text: reasoning)
                    }
                    ForEach(tools) { tool in
                        ToolCallCard(part: tool)
                    }
                }
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
    }

    private var summary: String {
        guard !tools.isEmpty else {
            return String(localized: "session.reasoning")
        }
        var reads = 0, searches = 0, edits = 0, commands = 0, others = 0
        for tool in tools {
            let name = (tool.toolName ?? "").lowercased()
            if name.contains("read") || name.contains("view") { reads += 1 }
            else if name.contains("search") || name.contains("grep") || name.contains("find") { searches += 1 }
            else if name.contains("edit") || name.contains("patch") || name.contains("write") { edits += 1 }
            else if name.contains("exec") || name.contains("shell") || name.contains("bash") || name.contains("terminal") || name.contains("cmd") {
                commands += 1
            } else { others += 1 }
        }
        var parts: [String] = []
        if edits > 0 { parts.append("Edited \(edits) file\(edits == 1 ? "" : "s")") }
        if reads > 0 { parts.append("read \(reads) file\(reads == 1 ? "" : "s")") }
        if searches > 0 { parts.append("\(searches) search\(searches == 1 ? "" : "es")") }
        if commands > 0 { parts.append("ran \(commands) command\(commands == 1 ? "" : "s")") }
        if others > 0 { parts.append("used \(others) tool\(others == 1 ? "" : "s")") }
        if parts.isEmpty, reasoning != nil { return String(localized: "session.reasoning") }
        return parts.joined(separator: ", ")
    }

    private var summaryIcon: String {
        let names = tools.map { ($0.toolName ?? "").lowercased() }.joined(separator: " ")
        if names.contains("edit") || names.contains("patch") || names.contains("write") { return "pencil" }
        if names.contains("search") || names.contains("grep") { return "magnifyingglass" }
        if names.contains("read") { return "book" }
        if reasoning != nil, tools.isEmpty { return "brain" }
        return "terminal"
    }
}
