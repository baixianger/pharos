import AppKit
import SwiftUI
import PharosClientKit

/// A small "?" that reveals an explanation — click for a popover (reliable and
/// discoverable), plus a hover tooltip as a bonus — so section chrome can stay
/// terse instead of carrying a paragraph of caption text.
struct HelpBadge: View {
    let text: String
    @State private var show = false
    var body: some View {
        Button { show.toggle() } label: {
            Image(systemName: "questionmark.circle").foregroundStyle(.secondary)
        }
        .buttonStyle(.plain)
        .help(text)
        .popover(isPresented: $show, arrowEdge: .bottom) {
            Text(.init(text))                       // renders the `code` backticks
                .font(.callout)
                .frame(width: 300, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .padding(14)
        }
    }
}

struct SettingsView: View {
    var initialTab: Int? = nil
    @State private var tab: Int

    private let destinations: [(title: String, icon: String)] = [
        ("General", "slider.horizontal.3"),
        ("Agents & CLI", "terminal"),
        ("Machines", "macbook.and.iphone")
    ]

    init(initialTab: Int? = nil) {
        self.initialTab = initialTab
        _tab = State(initialValue: initialTab ?? 0)
    }

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 4) {
                    Image(systemName: "point.3.filled.connected.trianglepath.dotted")
                        .font(.system(size: 22, weight: .semibold))
                        .foregroundStyle(.tint)
                    Text("Pharos")
                        .font(.title2.weight(.semibold))
                    Text("Control center")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 18)
                .padding(.top, 22)
                .padding(.bottom, 18)

                VStack(spacing: 4) {
                    ForEach(destinations.indices, id: \.self) { index in
                        Button {
                            withAnimation(.easeOut(duration: 0.16)) { tab = index }
                        } label: {
                            HStack(spacing: 11) {
                                Image(systemName: destinations[index].icon)
                                    .font(.system(size: 14, weight: .medium))
                                    .frame(width: 19)
                                Text(destinations[index].title)
                                    .font(.system(size: 13, weight: tab == index ? .semibold : .medium))
                                Spacer()
                            }
                            .foregroundStyle(tab == index ? .primary : .secondary)
                            .padding(.horizontal, 12)
                            .frame(height: 38)
                            .background {
                                if tab == index {
                                    RoundedRectangle(cornerRadius: 11, style: .continuous)
                                        .fill(.white.opacity(0.09))
                                }
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 8)

                Spacer()

                Text("Settings are local to this Pharos client. Session/Thread state lives in the Rust daemon.")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(18)
            }
            .frame(width: 196)
            .background(.black.opacity(0.12))

            Divider().opacity(0.45)

            VStack(spacing: 0) {
                HStack {
                    Text(destinations[tab].title)
                        .font(.title2.weight(.semibold))
                    Spacer()
                }
                .padding(.horizontal, 22)
                .padding(.vertical, 18)

                Divider().opacity(0.35)

                Group {
                    switch tab {
                    case 0: GeneralSettingsTab()
                    case 1: CLISettingsTab()
                    default: MachinesSettingsTab()
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(width: 780, height: 600)
        .background(.regularMaterial)
    }
}

// MARK: - General

private struct GeneralSettingsTab: View {
    @AppStorage("pharos.appearance", store: PharosPrefs.shared)
    private var appearance: AppearanceMode = .system
    @AppStorage("pharos.notifyOnFinish", store: PharosPrefs.shared)
    private var notifyOnFinish = true

    var body: some View {
        Form {
            Section("Appearance") {
                Picker("Theme", selection: $appearance) {
                    ForEach(AppearanceMode.allCases) { Text($0.label).tag($0) }
                }
                .pickerStyle(.segmented)
            }
            Section("Notifications") {
                Toggle("Notify when an agent finishes", isOn: $notifyOnFinish)
            }
        }
        .formStyle(.grouped)
    }
}

// MARK: - Agents & CLI

private struct CLISettingsTab: View {
    @State private var installStatus: String?

    var body: some View {
        Form {
            Section("Rust CLI") {
                Text("Mesh/Runtime CLI commands moved to the Rust `pharos` binary. Install helpers from the app package Contents/Helpers when packaging.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                LabeledContent("API base URL") {
                    Text(PharosClientBackend.configuration.baseURL.absoluteString)
                        .font(.system(.body, design: .monospaced))
                        .textSelection(.enabled)
                }
            }
            Section("Local CLI installer") {
                Button("Install `pharos` symlink…") {
                    installStatus = CLIInstaller.install("pharos")
                }
                if let installStatus {
                    Text(installStatus)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
    }
}

// MARK: - Machines

private struct MachinesSettingsTab: View {
    @State private var backendCheck: String?
    @State private var isCheckingBackend = false

    var body: some View {
        Form {
            Section("Rust backend") {
                Text("This Mac is a SwiftUI + WebKit client. Mesh sync, Runtime, and Thread/Session ownership live in `pharos-meshd` / `pharos-web`.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                LabeledContent("API base URL") {
                    HStack(spacing: 6) {
                        Text(PharosClientBackend.configuration.baseURL.absoluteString)
                            .font(.system(.body, design: .monospaced))
                            .textSelection(.enabled)
                        HelpBadge(text: "The default Pharos API is http://127.0.0.1:18790. Set `PHAROS_API_BASE_URL` to reach a different `pharos-web` instance.")
                    }
                }
                LabeledContent("Client backend") {
                    Text("rust-api")
                }
                HStack(spacing: 10) {
                    Button(isCheckingBackend ? "Checking…" : "Check backend") {
                        Task { await checkBackend() }
                    }
                    .disabled(isCheckingBackend)
                    if let backendCheck {
                        Text(backendCheck)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    /// Probe the configured endpoint and report either the honest reachable
    /// service identity or the actionable guidance (wrong app on the configured port,
    /// unreachable, unhealthy, contract mismatch).
    @MainActor
    private func checkBackend() async {
        isCheckingBackend = true
        defer { isCheckingBackend = false }
        let configuration = PharosClientBackend.configuration
        let probe = await PharosClientBackend.makeHTTPClient(configuration: configuration).probeBackend()
        if let guidance = PharosBackendDiagnostics.guidance(baseURL: configuration.baseURL, probe: probe) {
            backendCheck = guidance
        } else if case .reachable(let health) = probe {
            backendCheck = "Reachable · \(health.service) · contracts \(health.contractsVersion)"
        } else {
            backendCheck = "Unreachable"
        }
    }
}
