import XCTest
@testable import Pharos

final class AvatarTests: XCTestCase {

    // MARK: - 1. Deterministic Seed Generation

    func testDeterministicSeedGeneration() {
        let avatarA1 = WorkspaceWebState.Avatar(seed: "codex_agent_session_1")
        let avatarA2 = WorkspaceWebState.Avatar(seed: "codex_agent_session_1")
        let avatarB = WorkspaceWebState.Avatar(seed: "agy_agent_session_2")

        XCTAssertEqual(avatarA1, avatarA2)
        XCTAssertNotEqual(avatarA1, avatarB)
        XCTAssertTrue(WorkspaceWebState.Avatar.blobShapes.contains(avatarA1.shape))
        XCTAssertTrue(WorkspaceWebState.Avatar.seedColors.contains(avatarA1.color))
    }

    // MARK: - 2. Blob Shapes & Legacy Compatibility

    func testBlobShapesAndLegacyShapesCovered() {
        XCTAssertEqual(WorkspaceWebState.Avatar.blobShapes.count, 21)
        XCTAssertTrue(WorkspaceWebState.Avatar.blobShapes.contains("circle"))
        XCTAssertTrue(WorkspaceWebState.Avatar.blobShapes.contains("ghost"))
        XCTAssertTrue(WorkspaceWebState.Avatar.blobShapes.contains("cat"))
        for legacy in WorkspaceWebState.Avatar.legacyShapes {
            XCTAssertTrue(WorkspaceWebState.Avatar.shapes.contains(legacy))
        }
    }

    // MARK: - 3. Color Palette & Hex Mapping

    func testBlobColorsProduceValidLightHex() {
        XCTAssertGreaterThanOrEqual(WorkspaceWebState.Avatar.seedColors.count, 10)
        for color in WorkspaceWebState.Avatar.colors {
            let avatar = WorkspaceWebState.Avatar(shape: "circle", color: color)
            XCTAssertTrue(avatar.lightHex.hasPrefix("#") && avatar.lightHex.count == 7,
                          "Invalid hex for \(color): \(avatar.lightHex)")
        }
    }
}
