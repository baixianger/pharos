import XCTest
@testable import Pharos

/// R4.1: the Projects surface is hidden behind a default-off flag while its
/// backend, routes and stored projects stay intact.
final class FeatureFlagTests: XCTestCase {
    func testProjectsUIIsOffByDefault() {
        XCTAssertFalse(PharosFeatureFlags.projectsUI)
    }

    func testProjectsTabIsNotOfferedWhileTheFlagIsOff() {
        XCTAssertEqual(NavigationTab.enabledCases, [.sessions, .threads])
        XCTAssertFalse(NavigationTab.enabledCases.contains(.projects))
    }

    func testTheProjectsCaseStillExistsForTheBackendAndTheLaterRemoval() {
        // Hiding the UI must not delete the type: the shell still maps
        // `projects` rows, and turning the flag on restores the tab unchanged.
        XCTAssertTrue(NavigationTab.allCases.contains(.projects))
        XCTAssertEqual(NavigationTab.projects.rawValue, "Projects")
    }
}
