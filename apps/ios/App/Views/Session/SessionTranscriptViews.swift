import PharosDemoData
import SwiftUI

/// Session transcript as Slack-style rows. Chat text uses `SlackMessageRow`;
/// dsh stream parts (`reasoning` / `toolCall` / `usage` / `error` / streaming)
/// render as Slack-like left-accent attachment cards (same visual language as Channel).
struct SessionTranscriptView: View {
    let session: DemoSession
    let turns: [DemoSessionTurn]
    var isStreaming: Bool

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(turns) { turn in
                    SessionSlackTurnBlock(session: session, turn: turn)
                }
                if isStreaming {
                    SessionStreamStatusRow(
                        agentName: session.agentName,
                        title: String(localized: "session.streaming"),
                        subtitle: String(localized: "session.streaming.hint"),
                        accentHex: 0x0A84FF,
                        systemImage: "ellipsis.bubble",
                        showsProgress: true
                    )
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
    }
}

struct SessionSlackTurnBlock: View {
    let session: DemoSession
    let turn: DemoSessionTurn

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(turn.parts.enumerated()), id: \.element.id) { index, part in
                switch part.kind {
                case .userText:
                    SlackMessageRow(
                        message: DemoChatMessage(
                            id: part.id,
                            conversationId: turn.id,
                            senderName: String(localized: "session.you"),
                            text: part.text ?? "",
                            isFromCurrentUser: true,
                            senderRole: "human"
                        ),
                        showsHeader: true
                    )
                case .text:
                    SlackMessageRow(
                        message: DemoChatMessage(
                            id: part.id,
                            conversationId: turn.id,
                            senderName: session.agentName,
                            text: part.text ?? "",
                            isFromCurrentUser: false,
                            senderRole: "agent"
                        ),
                        // Header only if no prior agent activity already showed the avatar.
                        showsHeader: !hasPriorAgentActivity(before: index)
                    )
                case .reasoning:
                    agentActivityRow(at: index) {
                        SessionStreamCard(
                            title: part.summary?.isEmpty == false
                                ? part.summary!
                                : String(localized: "session.reasoning"),
                            subtitle: String(localized: "session.reasoning.card"),
                            accentHex: 0x8E8E93,
                            systemImage: "brain",
                            detail: part.text
                        )
                    }
                case .toolCall:
                    agentActivityRow(at: index) {
                        SessionToolStreamCard(part: part)
                    }
                case .usage:
                    if let usage = part.usageLabel {
                        agentActivityRow(at: index) {
                            SessionStreamCard(
                                title: String(localized: "session.usage"),
                                subtitle: usage,
                                accentHex: 0x636366,
                                systemImage: "chart.bar",
                                detail: nil
                            )
                        }
                    }
                case .error:
                    agentActivityRow(at: index) {
                        SessionStreamCard(
                            title: String(localized: "session.turnError"),
                            subtitle: part.text,
                            accentHex: 0xFF453A,
                            systemImage: "exclamationmark.triangle",
                            detail: nil
                        )
                    }
                }
            }
        }
    }

    private func hasPriorAgentActivity(before index: Int) -> Bool {
        turn.parts.prefix(index).contains { part in
            switch part.kind {
            case .text, .reasoning, .toolCall, .usage, .error: true
            case .userText: false
            }
        }
    }

    /// Stream cards sit under the agent column (avatar + optional name), not under the user.
    @ViewBuilder
    private func agentActivityRow<Content: View>(
        at index: Int,
        @ViewBuilder content: () -> Content
    ) -> some View {
        let showHeader = !hasPriorAgentActivity(before: index)
        HStack(alignment: .top, spacing: 10) {
            if showHeader {
                MemberAvatar(name: session.agentName, roleHint: "agent")
                    .accessibilityHidden(true)
            } else {
                Color.clear.frame(width: 36, height: 36)
            }

            VStack(alignment: .leading, spacing: 4) {
                if showHeader {
                    Text(session.agentName)
                        .font(.subheadline)
                        .fontWeight(.bold)
                        .foregroundStyle(.primary)
                }
                content()
            }
        }
        .padding(.vertical, showHeader ? 8 : 2)
        .accessibilityElement(children: .contain)
    }
}

/// Slack-like attachment card for stream metadata (reasoning / usage / error).
struct SessionStreamCard: View {
    let title: String
    var subtitle: String?
    let accentHex: UInt32
    let systemImage: String
    var detail: String?
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                if detail?.isEmpty == false {
                    withAnimation(.easeInOut(duration: 0.2)) { expanded.toggle() }
                }
            } label: {
                HStack(alignment: .top, spacing: 0) {
                    Rectangle()
                        .fill(Color(hex: accentHex))
                        .frame(width: 4)

                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: systemImage)
                            .font(.title3)
                            .foregroundStyle(Color(hex: accentHex))
                            .frame(width: 28)

                        VStack(alignment: .leading, spacing: 2) {
                            Text(title)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.primary)
                                .multilineTextAlignment(.leading)
                            if let subtitle, !subtitle.isEmpty {
                                Text(subtitle)
                                    .font(.caption)
                                    .foregroundStyle(Color.primary.opacity(0.72))
                                    .multilineTextAlignment(.leading)
                            }
                        }
                        Spacer(minLength: 0)
                        if detail?.isEmpty == false {
                            Image(systemName: "chevron.right")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .rotationEffect(.degrees(expanded ? 90 : 0))
                        }
                    }
                    .padding(10)
                }
            }
            .buttonStyle(.plain)

            if expanded, let detail, !detail.isEmpty {
                Text(detail)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 14)
                    .padding(.bottom, 10)
                    .transition(.opacity)
            }
        }
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Color(uiColor: .secondarySystemBackground))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(Color(uiColor: .separator).opacity(0.5), lineWidth: 0.5)
        )
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(title). \(subtitle ?? "")")
        .accessibilityHint(detail?.isEmpty == false ? String(localized: "session.card.expandHint") : "")
    }
}

struct SessionToolStreamCard: View {
    let part: DemoTurnPart
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.easeInOut(duration: 0.2)) { expanded.toggle() }
            } label: {
                HStack(alignment: .top, spacing: 0) {
                    Rectangle()
                        .fill(accent)
                        .frame(width: 4)

                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: toolIcon)
                            .font(.title3)
                            .foregroundStyle(accent)
                            .frame(width: 28)

                        VStack(alignment: .leading, spacing: 2) {
                            Text(part.toolName ?? "tool")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.primary)
                            Text(statusLabel)
                                .font(.caption)
                                .foregroundStyle(Color.primary.opacity(0.72))
                            if let input = part.toolInput, !input.isEmpty, !expanded {
                                Text(input)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                        }
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(expanded ? 90 : 0))
                    }
                    .padding(10)
                }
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
                .padding(.horizontal, 14)
                .padding(.bottom, 10)
                .transition(.opacity)
            }
        }
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Color(uiColor: .secondarySystemBackground))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(Color(uiColor: .separator).opacity(0.5), lineWidth: 0.5)
        )
    }

    private var accent: Color {
        switch part.toolStatus {
        case .running, .preparing: Color.phAccentBlue
        case .completed: Color.phAccentGreen
        case .failed: Color.phDestructive
        case .interrupted: Color.phWarning
        case .none: Color(hex: 0x1264A3)
        }
    }

    private var toolIcon: String {
        let name = (part.toolName ?? "").lowercased()
        if name.contains("read") { return "doc.text" }
        if name.contains("edit") || name.contains("write") || name.contains("patch") { return "pencil" }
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
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
            Text(body)
                .font(.caption.monospaced())
                .foregroundStyle(.primary)
        }
    }
}

struct SessionStreamStatusRow: View {
    let agentName: String
    let title: String
    var subtitle: String?
    var accentHex: UInt32 = 0x0A84FF
    let systemImage: String
    var showsProgress: Bool = false

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            MemberAvatar(name: agentName, roleHint: "agent")
                .accessibilityHidden(true)

            SessionStreamCard(
                title: title,
                subtitle: subtitle,
                accentHex: accentHex,
                systemImage: systemImage,
                detail: nil
            )
            .overlay(alignment: .topTrailing) {
                if showsProgress {
                    ProgressView()
                        .controlSize(.small)
                        .padding(12)
                }
            }
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(title)
    }
}
