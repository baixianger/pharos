import AppKit
import WebKit
import XCTest
@testable import Pharos

@MainActor
final class WorkspaceWebViewPortTests: XCTestCase {
    private final class LoadDelegate: NSObject, WKNavigationDelegate {
        let loaded: XCTestExpectation
        init(_ loaded: XCTestExpectation) { self.loaded = loaded }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { loaded.fulfill() }
    }

    /// Present so `transport.js` takes the native `pharosBridge` path instead of
    /// starting its web pollers/WebSocket (which would clobber injected state).
    private final class NoopBridge: NSObject, WKScriptMessageHandler {
        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {}
    }

    private final class Bridge: NSObject, WKScriptMessageHandler {
        let received: XCTestExpectation
        var action: String?
        init(_ received: XCTestExpectation) { self.received = received }
        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            action = (message.body as? [String: Any])?["action"] as? String
            received.fulfill()
        }
    }

    func testBundledWorkspaceRendersNativeState() async throws {
        let url = try XCTUnwrap(WorkspaceWebView.pageURL)
        let loaded = expectation(description: "workspace loaded")
        let delegate = LoadDelegate(loaded)
        let received = expectation(description: "native bridge action")
        let bridge = Bridge(received)
        let config = WKWebViewConfiguration()
        config.userContentController.add(bridge, name: "pharosBridge")
        let webView = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 600), configuration: config)
        webView.navigationDelegate = delegate
        webView.loadFileURL(url, allowingReadAccessTo: url.deletingLastPathComponent())
        await fulfillment(of: [loaded], timeout: 15)
        let result: String = try await withCheckedThrowingContinuation { continuation in
            webView.callAsyncJavaScript("""
            window.pharosWorkspace.update({ tab:'sessions', selection:'s', title:'Native test', theme:'light',
              rows:[{id:'s',title:'Native test',subtitle:'',identity:{shape:'sphere',color:'black'},members:[]}],
              identity:{shape:'sphere',color:'black'}, activity:'idle', canSend:true, detail:null,
              turns:[], streamingText:'', reasoningText:'', tools:[], approval:null, goal:null,
              todos:[], messages:[], members:[], error:null });
            return document.querySelector('.gb-bot-list').textContent;
            """, arguments: [:], in: nil, in: .page) { outcome in
                switch outcome {
                case .success(let value): continuation.resume(returning: value as? String ?? "")
                case .failure(let error): continuation.resume(throwing: error)
                }
            }
        }
        XCTAssertTrue(result.contains("Native test"), "returned: \(result)")
        _ = try await webView.evaluateJavaScript("document.querySelector('[data-action=settings]').click()")
        await fulfillment(of: [received], timeout: 5)
        XCTAssertEqual(bridge.action, "settings")
        webView.configuration.userContentController.removeScriptMessageHandler(forName: "pharosBridge")
        withExtendedLifetime(delegate) {}
    }

    /// The real bridge path: encode the native `WorkspaceWebState` exactly like
    /// `WorkspaceWebView.Coordinator` does, hand it to the bundled page, and
    /// assert `workspace.js` renders the typed configuration controls and
    /// capability gates from it.
    func testEncodedNativeStateDrivesConfigurationAndCapabilityGates() async throws {
        let bridge = NoopBridge()
        let (webView, delegate) = try await loadedWebView(bridge: bridge)

        let supported = workspaceState(
            configurationControls: [
                .select(id: "model", name: "Model", currentValue: "gpt-5",
                        options: [.init(value: "gpt-5", name: "gpt-5"), .init(value: "gpt-6", name: "gpt-6")],
                        readOnly: false),
                .select(id: "mode", name: "Mode", currentValue: "safe",
                        options: [.init(value: "safe", name: "Safe"), .init(value: "yolo", name: "YOLO")],
                        readOnly: false),
            ],
            capabilities: ["attachments": true, "commands": false, "stop": true, "revive": false]
        )
        let first = try await render(supported, in: webView, inspect: """
            document.querySelector('[data-action=composer-menu]').click();
            document.querySelector('[data-action=details]').click();
            const container = document.querySelector('#session-config-controls');
            const selects = [...container.querySelectorAll('select')].map(select => ({
              configId: select.dataset.configId, value: select.value, disabled: select.disabled,
              options: [...select.options].map(option => option.value)
            }));
            return JSON.stringify({
              hidden: container.hidden,
              selects,
              menu: document.querySelector('.gb-composer-menu').textContent,
              stopDisabled: document.querySelector('.gb-detail-content [data-action=stop]')?.disabled ?? null,
              reviveDisabled: document.querySelector('.gb-detail-content [data-action=revive]')?.disabled ?? null
            });
            """)
        XCTAssertFalse(first["hidden"] as? Bool ?? true, "selected session configuration is visible")
        let selects = try XCTUnwrap(first["selects"] as? [[String: Any]])
        XCTAssertEqual(selects.map { $0["configId"] as? String }, ["model", "mode"])
        XCTAssertEqual(selects[0]["value"] as? String, "gpt-5")
        XCTAssertEqual(selects[0]["disabled"] as? Bool, false)
        XCTAssertEqual(selects[1]["value"] as? String, "safe")
        XCTAssertEqual(selects[0]["options"] as? [String], ["gpt-5", "gpt-6"])
        XCTAssertTrue((first["menu"] as? String ?? "").contains("Add text files"), "attachment capability enables the composer menu item")
        XCTAssertEqual(first["stopDisabled"] as? Bool, false, "stop is advertised by the adapter")
        XCTAssertEqual(first["reviveDisabled"] as? Bool, true, "revive stays disabled when the adapter does not advertise it")

        let unavailable = workspaceState(
            configurationControls: [.status(name: "Configuration unavailable")],
            capabilities: ["attachments": false, "commands": false, "stop": false, "revive": false]
        )
        let second = try await render(unavailable, in: webView, inspect: """
            document.querySelector('[data-action=composer-menu]').click();
            document.querySelector('[data-action=composer-menu]').click();
            const container = document.querySelector('#session-config-controls');
            return JSON.stringify({
              hidden: container.hidden,
              notice: container.textContent,
              selects: container.querySelectorAll('select').length,
              menu: document.querySelector('.gb-composer-menu').textContent,
              stopDisabled: document.querySelector('[data-action=stop]')?.disabled ?? null
            });
            """)
        XCTAssertFalse(second["hidden"] as? Bool ?? true)
        XCTAssertEqual(second["notice"] as? String, "Configuration unavailable")
        XCTAssertEqual(second["selects"] as? Int, 0)
        XCTAssertFalse((second["menu"] as? String ?? "").contains("Add text files"), "no attachment capability, no attach item")
        XCTAssertEqual(second["stopDisabled"] as? Bool, true, "stop stays disabled when not advertised")
        withExtendedLifetime((delegate, bridge)) {}
    }

    /// P12 sidebar grid: assert the rendered geometry from the live DOM in the real
    /// WKWebView instead of trusting the CSS text. Every number below is a
    /// `getBoundingClientRect()` / `getComputedStyle()` read of the bundled page.
    ///
    /// Deliberately not asserted: the 24×24 row-action hit area. This phase adds no
    /// session row actions (they are P13/P14), so there is no element to measure —
    /// the token exists in CSS/Swift but has no rendered instance yet.
    func testSidebarIconGridGeometry() async throws {
        let bridge = NoopBridge()
        let (webView, delegate) = try await loadedWebView(
            bridge: bridge, size: NSSize(width: 1024, height: 768))
        let state = workspaceState(rows: [
            .init(id: "a", title: "Alpha", subtitle: "codex",
                  identity: .init(shape: "sphere", color: "black")),
            .init(id: "b", title: "Beta", subtitle: "claude",
                  identity: .init(shape: "sphere", color: "black")),
        ])
        let geometry = try await render(state, in: webView, inspect: """
            const box = element => {
              const rect = element.getBoundingClientRect();
              return { x: rect.x, y: rect.y, width: rect.width, height: rect.height,
                       cx: rect.x + rect.width / 2, cy: rect.y + rect.height / 2 };
            };
            const hit = document.querySelector('.gb-side-top .gb-icon');
            const hitStyle = getComputedStyle(hit);
            const glyph = hit.querySelector('svg');
            const rows = [...document.querySelectorAll('.gb-bot-list .gb-bot')];
            const avatar = rows[0].querySelector('.gb-avatar');
            const copy = rows[0].querySelector('.gb-bot-copy');
            const title = copy.querySelector('span');
            const tab = document.querySelector('.gb-tabs button');
            const symbol = document.querySelector('#sidebar');
            return JSON.stringify({
              viewport: { width: window.innerWidth, height: window.innerHeight },
              hit: box(hit), hitRadius: hitStyle.borderTopLeftRadius,
              hitBorder: hitStyle.borderTopWidth, glyph: box(glyph),
              rows: rows.map(box),
              rowGap: rows.length > 1
                ? rows[1].getBoundingClientRect().top - rows[0].getBoundingClientRect().bottom
                : -1,
              avatar: box(avatar), copy: box(copy), title: box(title), tab: box(tab),
              viewBox: symbol.getAttribute('viewBox'),
              strokeAttribute: symbol.getAttribute('stroke-width'),
              strokeComputed: getComputedStyle(glyph).strokeWidth
            });
            """)

        let viewport = try XCTUnwrap(geometry["viewport"] as? [String: Any])
        XCTAssertEqual(try XCTUnwrap(viewport["width"] as? Double), 1024, accuracy: 1,
                       "the geometry test pins the expanded 280px sidebar layout")

        // Toolbar icon button: 28×28 hit, radius 8, no border, 16px glyph centred on it.
        let hit = try XCTUnwrap(geometry["hit"] as? [String: Any])
        XCTAssertEqual(try XCTUnwrap(hit["width"] as? Double), 28, accuracy: 0.5, "toolbar icon hit width")
        XCTAssertEqual(try XCTUnwrap(hit["height"] as? Double), 28, accuracy: 0.5, "toolbar icon hit height")
        XCTAssertEqual(geometry["hitRadius"] as? String, "8px", "toolbar hit radius")
        XCTAssertEqual(geometry["hitBorder"] as? String, "0px", "toolbar hit has no border")
        let glyph = try XCTUnwrap(geometry["glyph"] as? [String: Any])
        XCTAssertEqual(try XCTUnwrap(glyph["width"] as? Double), 16, accuracy: 0.5, "default glyph box")
        XCTAssertEqual(try XCTUnwrap(glyph["height"] as? Double), 16, accuracy: 0.5, "default glyph box")
        XCTAssertEqual(try XCTUnwrap(glyph["cx"] as? Double),
                       try XCTUnwrap(hit["cx"] as? Double), accuracy: 0.5, "glyph centres on the hit box")
        XCTAssertEqual(try XCTUnwrap(glyph["cy"] as? Double),
                       try XCTUnwrap(hit["cy"] as? Double), accuracy: 0.5, "glyph centres on the hit box")

        // Rows: a 40px two-line track, 2px list gap, 24px avatar, one centred track.
        let rowRects = try XCTUnwrap(geometry["rows"] as? [[String: Any]])
        XCTAssertEqual(rowRects.count, 2)
        for row in rowRects {
            XCTAssertEqual(try XCTUnwrap(row["height"] as? Double), 40, accuracy: 0.5, "two-line row height")
        }
        XCTAssertEqual(try XCTUnwrap(geometry["rowGap"] as? Double), 2, accuracy: 0.5, "list gap")
        let firstRow = try XCTUnwrap(rowRects.first)
        let rowCentre = try XCTUnwrap(firstRow["cy"] as? Double)
        let avatar = try XCTUnwrap(geometry["avatar"] as? [String: Any])
        XCTAssertEqual(try XCTUnwrap(avatar["width"] as? Double), 24, accuracy: 0.5, "avatar size")
        XCTAssertEqual(try XCTUnwrap(avatar["height"] as? Double), 24, accuracy: 0.5, "avatar size")
        XCTAssertEqual(try XCTUnwrap(avatar["cy"] as? Double), rowCentre, accuracy: 0.5,
                       "avatar centres on the row track")
        let copy = try XCTUnwrap(geometry["copy"] as? [String: Any])
        XCTAssertEqual(try XCTUnwrap(copy["cy"] as? Double), rowCentre, accuracy: 0.5,
                       "title column centres on the row track")
        let title = try XCTUnwrap(geometry["title"] as? [String: Any])
        XCTAssertEqual(try XCTUnwrap(title["height"] as? Double), 18, accuracy: 0.5, "title line box 18")
        XCTAssertEqual(try XCTUnwrap(title["cy"] as? Double), rowCentre - 7, accuracy: 0.5,
                       "two-line title line sits 7px above the track centre (draft §A.8)")

        // Pill tab hit height joins the 28px toolbar baseline; the pill shape stays.
        let tab = try XCTUnwrap(geometry["tab"] as? [String: Any])
        XCTAssertEqual(try XCTUnwrap(tab["height"] as? Double), 28, accuracy: 0.5, "pill tab hit height")

        // One artwork grid: 16×16 viewBox with the uniform 1.25 stroke.
        XCTAssertEqual(geometry["viewBox"] as? String, "0 0 16 16")
        XCTAssertEqual(geometry["strokeAttribute"] as? String, "1.25")
        XCTAssertEqual(geometry["strokeComputed"] as? String, "1.25px")
        withExtendedLifetime((delegate, bridge)) {}
    }

    // MARK: - Helpers

    private func loadedWebView(
        bridge: WKScriptMessageHandler? = nil,
        size: NSSize = NSSize(width: 800, height: 600)
    ) async throws -> (WKWebView, LoadDelegate) {
        let url = try XCTUnwrap(WorkspaceWebView.pageURL)
        let loaded = expectation(description: "workspace loaded")
        let delegate = LoadDelegate(loaded)
        let configuration = WKWebViewConfiguration()
        if let bridge { configuration.userContentController.add(bridge, name: "pharosBridge") }
        let webView = WKWebView(frame: NSRect(origin: .zero, size: size),
                                configuration: configuration)
        webView.navigationDelegate = delegate
        webView.loadFileURL(url, allowingReadAccessTo: url.deletingLastPathComponent())
        await fulfillment(of: [loaded], timeout: 15)
        return (webView, delegate)
    }

    private func workspaceState(
        configurationControls: [WorkspaceWebState.SessionConfigControl] = [],
        capabilities: [String: Bool] = [:],
        showsProjectsTab: Bool = false,
        rows: [WorkspaceWebState.Row]? = nil
    ) -> WorkspaceWebState {
        WorkspaceWebState(
            tab: "sessions", selection: "s", title: "Native test", theme: "light",
            rows: rows ?? [.init(id: "s", title: "Native test", subtitle: "",
                                 identity: .init(shape: "sphere", color: "black"))],
            identity: .init(shape: "sphere", color: "black"),
            detail: .init(sessionID: "s", agent: "codex", host: "mini", status: "idle",
                          workspace: "/tmp/project", model: "gpt-5", mode: "safe", models: ["gpt-5"]),
            turns: [], streamingText: "", reasoningText: "", tools: [], approval: nil,
            sessionConfiguration: configurationControls,
            capabilities: capabilities,
            showsProjectsTab: showsProjectsTab,
            messages: [], members: [], error: nil
        )
    }

    /// R4.1: the Projects tab and both add-project entry points are hidden while
    /// `PharosFeatureFlags.projectsUI` is off, and come back together when it is
    /// on — the markup and the project routes are untouched either way.
    func testProjectsSurfaceFollowsTheDefaultOffFlag() async throws {
        let bridge = NoopBridge()
        let (webView, delegate) = try await loadedWebView(bridge: bridge)
        let inspect = """
            return JSON.stringify({
              tabHidden: document.querySelector('[data-tab="projects"]').hidden,
              buttons: [...document.querySelectorAll('[data-action="addProject"]')].map(button => button.hidden),
              visibleTabs: [...document.querySelectorAll('[data-tab]')].filter(tab => !tab.hidden).map(tab => tab.dataset.tab)
            });
            """

        let off = try await render(workspaceState(), in: webView, inspect: inspect)
        XCTAssertEqual(off["tabHidden"] as? Bool, true, "Projects tab hidden while the flag is off")
        XCTAssertEqual(off["visibleTabs"] as? [String], ["sessions", "threads"])
        let hiddenButtons = try XCTUnwrap(off["buttons"] as? [Bool])
        XCTAssertFalse(hiddenButtons.isEmpty, "the page still ships its add-project entry points")
        XCTAssertTrue(hiddenButtons.allSatisfy { $0 }, "every add-project entry point is hidden: \(hiddenButtons)")

        let on = try await render(workspaceState(showsProjectsTab: true), in: webView, inspect: inspect)
        XCTAssertEqual(on["tabHidden"] as? Bool, false, "Projects tab returns when the flag is on")
        XCTAssertEqual(on["visibleTabs"] as? [String], ["sessions", "threads", "projects"])
        let shownButtons = try XCTUnwrap(on["buttons"] as? [Bool])
        XCTAssertTrue(shownButtons.allSatisfy { !$0 }, "add-project entry points return with the flag: \(shownButtons)")
        withExtendedLifetime((delegate, bridge)) {}
    }

    /// Mirrors `WorkspaceWebView.Coordinator.sync()`: encode the state, then
    /// hand the JSON object to `window.pharosWorkspace.update(state)`.
    private func render(
        _ state: WorkspaceWebState,
        in webView: WKWebView,
        inspect script: String
    ) async throws -> [String: Any] {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        let data = try encoder.encode(state)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let result: String = try await withCheckedThrowingContinuation { continuation in
            webView.callAsyncJavaScript("""
            window.pharosWorkspace.update(state);
            \(script)
            """, arguments: ["state": json], in: nil, in: .page) { outcome in
                switch outcome {
                case .success(let value): continuation.resume(returning: value as? String ?? "")
                case .failure(let error): continuation.resume(throwing: error)
                }
            }
        }
        let resultData = try XCTUnwrap(result.data(using: .utf8))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: resultData) as? [String: Any])
    }
}
