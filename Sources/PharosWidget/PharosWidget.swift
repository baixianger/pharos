// Pharos — Desktop / Notification Center widget showing AI subscription & agent usage.
// Reads `~/Library/Application Support/Pharos/quota-snapshot.json` written by Pharos.app;
// never touches raw credentials or makes network calls.
//
// Layout mirrors Ad Libitum following Apple's HIG for widgets:
//   • system content margins — no custom outer padding
//   • no text below 11 pt; system font, monospaced digits
//   • small = hottest window; medium/large/xl add layers without stretching
//   • color is never the sole signal — every gauge carries its number and reset timer
import PharosClientKit
import SwiftUI
import WidgetKit

// MARK: - Timeline

struct PharosQuotaEntry: TimelineEntry {
    var date: Date
    var snapshot: QuotaSnapshot?
}

struct PharosQuotaTimeline: TimelineProvider {
    func placeholder(in context: Context) -> PharosQuotaEntry {
        PharosQuotaEntry(date: .now, snapshot: .sample)
    }

    func getSnapshot(in context: Context, completion: @escaping (PharosQuotaEntry) -> Void) {
        completion(PharosQuotaEntry(date: .now, snapshot: QuotaSnapshotStore.load() ?? .sample))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<PharosQuotaEntry>) -> Void) {
        let entry = PharosQuotaEntry(date: .now, snapshot: QuotaSnapshotStore.load())
        completion(Timeline(entries: [entry], policy: .after(.now.addingTimeInterval(15 * 60))))
    }
}

// MARK: - Shared visual blocks

private func quotaLevelColor(_ percent: Double) -> Color {
    switch QuotaThresholdLevel.from(percent: percent) {
    case .ok: return .green
    case .warning: return .orange
    case .critical: return .red
    }
}

private struct QuotaRing: View {
    var fraction: Double
    var lineWidth: CGFloat

    var body: some View {
        ZStack {
            Circle().stroke(.quaternary, lineWidth: lineWidth)
            Circle()
                .trim(from: 0, to: max(0.001, fraction))
                .stroke(
                    quotaLevelColor(fraction * 100),
                    style: StrokeStyle(lineWidth: lineWidth, lineCap: .round)
                )
                .rotationEffect(.degrees(-90))
                .widgetAccentable()
        }
    }
}

private struct QuotaLinearBar: View {
    var fraction: Double

    var body: some View {
        GeometryReader { geometry in
            ZStack(alignment: .leading) {
                Capsule().fill(.quaternary)
                Capsule()
                    .fill(quotaLevelColor(fraction * 100))
                    .frame(width: max(4, geometry.size.width * fraction))
                    .widgetAccentable()
            }
        }
        .frame(height: 6)
    }
}

private struct QuotaPercentLabel: View {
    var value: Double
    var size: CGFloat

    var body: some View {
        Text("\(Int(value.rounded()))%")
            .font(.system(size: size, weight: .semibold, design: .rounded).monospacedDigit())
            .minimumScaleFactor(0.7)
            .lineLimit(1)
    }
}

private struct QuotaResetText: View {
    var date: Date?

    var body: some View {
        let text = compactQuotaReset(date)
        if text.isEmpty {
            Text(" ")
        } else {
            Text(text).font(.system(size: 11, design: .monospaced))
        }
    }
}

private struct QuotaEmptyState: View {
    var body: some View {
        Text("Open Pharos to refresh machine quota…")
            .font(.system(size: 11))
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center)
    }
}

// MARK: - Small: hottest window closest to limit

private struct QuotaSmallView: View {
    var snapshot: QuotaSnapshot

    var body: some View {
        let connected = snapshot.connectedProviders
        if let provider = connected.max(by: { ($0.hottest?.usedPercent ?? 0) < ($1.hottest?.usedPercent ?? 0) }),
           let window = provider.hottest {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 4) {
                    Text(provider.name).font(.headline).lineLimit(1)
                    Spacer(minLength: 0)
                    if let machine = snapshot.displayName ?? (!snapshot.machineId.isEmpty ? snapshot.machineId : nil) {
                        Text(machine)
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                ZStack {
                    QuotaRing(fraction: window.fraction, lineWidth: 8)
                    QuotaPercentLabel(value: window.usedPercent, size: 22)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                VStack(alignment: .leading, spacing: 0) {
                    Text(window.title).font(.system(size: 11, weight: .medium)).lineLimit(1)
                    QuotaResetText(date: window.resetsAt)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
        } else {
            QuotaEmptyState()
        }
    }
}

// MARK: - Medium: up to 4 connected providers side by side

private struct QuotaMediumView: View {
    var snapshot: QuotaSnapshot

    var body: some View {
        let connected = snapshot.connectedProviders
        if connected.isEmpty {
            QuotaEmptyState()
        } else {
            VStack(spacing: 8) {
                HStack(alignment: .top, spacing: 8) {
                    ForEach(connected.prefix(4)) { provider in
                        if let window = provider.hottest {
                            VStack(spacing: 4) {
                                ZStack {
                                    QuotaRing(fraction: window.fraction, lineWidth: 6)
                                    QuotaPercentLabel(value: window.usedPercent, size: 15)
                                }
                                .frame(width: 58, height: 58)
                                Text(provider.name)
                                    .font(.system(size: 11, weight: .semibold))
                                    .lineLimit(1)
                                Text(window.group ?? window.label)
                                    .font(.system(size: 11))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                QuotaResetText(date: window.resetsAt)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                            .frame(maxWidth: .infinity)
                        }
                    }
                }
                Spacer(minLength: 0)
            }
        }
    }
}

// MARK: - Large / ExtraLarge: per-provider windows with linear bars

private struct QuotaProviderBlock: View {
    var provider: QuotaProvider
    var maxWindows: Int

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                Text(provider.name).font(.system(size: 13, weight: .semibold))
                if let account = provider.accountLabel ?? provider.plan {
                    Text(account).font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            ForEach(Array(provider.windows.prefix(maxWindows).enumerated()), id: \.offset) { _, window in
                HStack(spacing: 8) {
                    Text(window.title)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .frame(width: 110, alignment: .leading)
                    QuotaLinearBar(fraction: window.fraction)
                    Text("\(Int(window.usedPercent.rounded()))%")
                        .font(.system(size: 11, weight: .semibold).monospacedDigit())
                        .frame(width: 36, alignment: .trailing)
                    QuotaResetText(date: window.resetsAt)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .frame(width: 44, alignment: .trailing)
                }
            }
        }
    }
}

private struct QuotaLargeView: View {
    var snapshot: QuotaSnapshot
    var columns: Int

    var body: some View {
        let connected = snapshot.connectedProviders
        if connected.isEmpty {
            QuotaEmptyState()
        } else {
            VStack(alignment: .leading, spacing: 12) {
                LazyVGrid(
                    columns: Array(repeating: GridItem(.flexible(), spacing: 16, alignment: .top), count: columns),
                    alignment: .leading,
                    spacing: 12
                ) {
                    ForEach(connected.prefix(columns * 4)) { provider in
                        QuotaProviderBlock(provider: provider, maxWindows: 3)
                    }
                }
                Spacer(minLength: 0)
            }
        }
    }
}

// MARK: - Root

private struct PharosQuotaView: View {
    @Environment(\.widgetFamily) private var family
    var entry: PharosQuotaEntry

    var body: some View {
        Group {
            if let snapshot = entry.snapshot {
                switch family {
                case .systemSmall: QuotaSmallView(snapshot: snapshot)
                case .systemMedium: QuotaMediumView(snapshot: snapshot)
                case .systemExtraLarge: QuotaLargeView(snapshot: snapshot, columns: 2)
                default: QuotaLargeView(snapshot: snapshot, columns: 1)
                }
            } else {
                QuotaEmptyState()
            }
        }
        .containerBackground(.background, for: .widget)
    }
}

@main
struct PharosWidgetBundle: WidgetBundle {
    var body: some Widget {
        PharosQuotaWidget()
    }
}

struct PharosQuotaWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "PharosQuotaWidget", provider: PharosQuotaTimeline()) { entry in
            PharosQuotaView(entry: entry)
        }
        .configurationDisplayName("Pharos Quota")
        .description("Per-machine AI coding agent quota windows and reset timers.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .systemExtraLarge])
    }
}

extension QuotaSnapshot {
    static let sample = QuotaSnapshot(
        machineId: "local",
        displayName: "This Mac",
        updatedAt: .now,
        providers: [
            QuotaProvider(
                id: "claude",
                name: "Claude",
                plan: "Max",
                windows: [
                    QuotaWindow(label: "5h", usedPercent: 42, resetsAt: .now.addingTimeInterval(7200)),
                    QuotaWindow(label: "Week", usedPercent: 71, resetsAt: .now.addingTimeInterval(3 * 86_400)),
                ],
                sessionCount: 3
            ),
            QuotaProvider(
                id: "codex",
                name: "Codex",
                plan: "Plus",
                windows: [
                    QuotaWindow(label: "5h", usedPercent: 18, resetsAt: .now.addingTimeInterval(3600)),
                    QuotaWindow(label: "Week", usedPercent: 34, resetsAt: .now.addingTimeInterval(4 * 86_400)),
                ],
                sessionCount: 2
            ),
            QuotaProvider(
                id: "antigravity",
                name: "Antigravity",
                windows: [
                    QuotaWindow(label: "Week", group: "Gemini", usedPercent: 64, resetsAt: .now.addingTimeInterval(2 * 86_400)),
                ],
                sessionCount: 1
            ),
        ]
    )
}
