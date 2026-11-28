// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "PharosAPI",
    platforms: [
        .iOS(.v17),
        .macOS(.v14),
    ],
    products: [
        .library(name: "PharosAPI", targets: ["PharosAPI"]),
        .library(name: "PharosServerAPI", targets: ["PharosServerAPI"]),
        .library(name: "PharosNodeAPI", targets: ["PharosNodeAPI"]),
        .library(name: "PharosStreaming", targets: ["PharosStreaming"]),
        .library(name: "PharosDemoData", targets: ["PharosDemoData"]),
        .executable(name: "PharosAPISmoke", targets: ["PharosAPISmoke"]),
    ],
    dependencies: [
        // Checked 2026-11-28 against apple/swift-openapi-generator releases + docs.
        .package(url: "https://github.com/apple/swift-openapi-generator", from: "1.14.0"),
        .package(url: "https://github.com/apple/swift-openapi-runtime", from: "1.13.0"),
        .package(url: "https://github.com/apple/swift-openapi-urlsession", from: "1.4.0"),
        .package(url: "https://github.com/apple/swift-http-types", from: "1.0.0"),
    ],
    targets: [
        .target(
            name: "PharosServerAPI",
            dependencies: [
                .product(name: "OpenAPIRuntime", package: "swift-openapi-runtime"),
                .product(name: "OpenAPIURLSession", package: "swift-openapi-urlsession"),
            ],
            plugins: [
                .plugin(name: "OpenAPIGenerator", package: "swift-openapi-generator"),
            ]
        ),
        .target(
            name: "PharosNodeAPI",
            dependencies: [
                .product(name: "OpenAPIRuntime", package: "swift-openapi-runtime"),
                .product(name: "OpenAPIURLSession", package: "swift-openapi-urlsession"),
            ],
            plugins: [
                .plugin(name: "OpenAPIGenerator", package: "swift-openapi-generator"),
            ]
        ),
        .target(
            name: "PharosStreaming",
            dependencies: [
                .product(name: "OpenAPIRuntime", package: "swift-openapi-runtime"),
            ]
        ),
        .target(
            name: "PharosDemoData",
            dependencies: []
        ),
        .target(
            name: "PharosAPI",
            dependencies: [
                "PharosServerAPI",
                "PharosNodeAPI",
                "PharosStreaming",
                "PharosDemoData",
                .product(name: "OpenAPIRuntime", package: "swift-openapi-runtime"),
                .product(name: "OpenAPIURLSession", package: "swift-openapi-urlsession"),
                .product(name: "HTTPTypes", package: "swift-http-types"),
            ]
        ),
        .executableTarget(
            name: "PharosAPISmoke",
            dependencies: ["PharosDemoData", "PharosStreaming"]
        ),
        // XCTest targets require full Xcode (MacBook Air). This Mac is CLT-only.
        .testTarget(
            name: "PharosAPITests",
            dependencies: ["PharosAPI", "PharosDemoData"]
        ),
        .testTarget(
            name: "PharosDemoDataTests",
            dependencies: ["PharosDemoData"]
        ),
    ]
)
