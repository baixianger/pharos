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

        try await app.performAccessibilityAudit()
    }
}
