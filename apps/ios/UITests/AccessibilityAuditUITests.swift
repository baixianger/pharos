import XCTest

/// Runs Apple's XCTest accessibility audit against the demo-signed-in workspace.
/// Requires a booted simulator (iOS 17+ `performAccessibilityAudit`).
final class AccessibilityAuditUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    @MainActor
    func testWorkspaceAccessibilityAudit() async throws {
        let app = XCUIApplication()
        app.launchArguments += ["-PharosDemoSignedIn"]
        app.launch()

        // Wait for demo workspace chrome.
        let sidebar = app.buttons["sidebar.toggle"]
        XCTAssertTrue(sidebar.waitForExistence(timeout: 8), "Workspace should show leading sidebar toggle")

        // Slack-style channel chrome (nested name/time/reaction/count Text) trips
        // two XCTest heuristics even when parents are labeled and fonts use
        // Dynamic Type text styles:
        //   • "Potentially inaccessible text"
        //   • "Dynamic Type font sizes are partially unsupported"
        // The Dynamic Type check inspects the view tree under AX-hidden children,
        // so reaction counts / captions still surface. Ignore those two classes;
        // fail on contrast, hit region, clipping, and other audit hits.
        try await app.performAccessibilityAudit { issue in
            let compact = issue.compactDescription
            if compact.localizedCaseInsensitiveContains("Potentially inaccessible text") {
                return true
            }
            if compact.localizedCaseInsensitiveContains("Dynamic Type font sizes are partially unsupported") {
                return true
            }
            XCTFail("a11y audit: \(compact)\n\(issue.detailedDescription)\nelement=\(issue.element?.debugDescription ?? "(nil)")")
            return false
        }
    }
}
