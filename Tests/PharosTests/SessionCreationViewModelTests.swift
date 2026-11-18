import Foundation
import XCTest
import PharosClientKit
@testable import Pharos

private final class CreationURLProtocol: URLProtocol {
    nonisolated(unsafe) static var respond: ((URLRequest) -> (Int, String))?
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        let (code, body) = Self.respond!(request)
        client?.urlProtocol(self, didReceive: HTTPURLResponse(url: request.url!, statusCode: code, httpVersion: nil, headerFields: ["Content-Type": "application/json"])!, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

@MainActor
final class SessionCreationViewModelTests: XCTestCase {
    private let created = #"{"sessionId":"new-session","machineId":"local","agentType":"opencode","workspacePath":"/repo","title":"New","status":"idle","updatedAt":"2026-11-17T00:00:00Z","avatarSeed":"new"}"#

    func testNativePageUsesTheConfiguredBackendOriginForHttpAndWebSockets() {
        let service = HttpPharosClientService(configuration: .init(baseURL: URL(string: "http://127.0.0.1:53101")!))
        XCTAssertEqual(WorkspaceWebView.serverPageURL(for: service)?.absoluteString, "http://127.0.0.1:53101/workspace.html")
        XCTAssertNil(WorkspaceWebView.serverPageURL(for: MockPharosClientService()))
    }

    private nonisolated func installResponses(post: @escaping (URLRequest) -> (Int, String)) {
        CreationURLProtocol.respond = { request in
            if request.httpMethod == "POST" { return post(request) }
            switch request.url!.path {
            case "/api/v1/hosts":
                return (200, #"{"hosts":[{"hostId":"local","displayName":"This Mac","reachable":true,"isThisHost":true},{"hostId":"remote","displayName":"Peer","reachable":true,"isThisHost":false}]}"#)
            case "/api/v1/hosts/local/agents", "/api/v1/hosts/remote/agents":
                return (200, #"{"agents":[{"provider":"claude","installed":true,"loggedIn":true,"probe":"test"}]}"#)
            case "/api/v1/agent-instances":
                return (200, #"{"instances":[{"provider":"acp","id":"same"},{"provider":"opencode","id":"same"}]}"#)
            case "/api/v1/hosts/local/fs":
                let path = URLComponents(url: request.url!, resolvingAgainstBaseURL: false)?.queryItems?.first(where: { $0.name == "path" })?.value ?? "/repo"
                let value: [String: Any] = ["path": path, "crumbs": [], "entries": [["name": "child", "path": "/repo/child", "isGitRepo": false]]]
                return (200, String(data: try! JSONSerialization.data(withJSONObject: value), encoding: .utf8)!)
            case "/api/v1/hosts/remote/fs":
                return (200, #"{"path":"/remote","crumbs":[],"entries":[]}"#)
            case "/api/v1/hosts/local/worktrees":
                return (200, #"{"worktrees":[{"path":"/repo","branch":"main"}]}"#)
            default: return (404, #"{"error":"unexpected route"}"#)
            }
        }
    }

    private func model(post: @escaping (URLRequest) -> (Int, String)) -> SessionCreationViewModel {
        installResponses(post: post)
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [CreationURLProtocol.self]
        let client = HttpPharosClientService(configuration: .init(baseURL: URL(string: "http://creation.test")!), session: URLSession(configuration: configuration))
        return SessionCreationViewModel(clientService: client)
    }

    private nonisolated func body(_ request: URLRequest) -> [String: Any] {
        var data = request.httpBody ?? Data()
        if let stream = request.httpBodyStream {
            stream.open(); defer { stream.close() }
            var buffer = [UInt8](repeating: 0, count: 1024)
            while stream.hasBytesAvailable {
                let count = stream.read(&buffer, maxLength: buffer.count)
                if count <= 0 { break }
                data.append(contentsOf: buffer.prefix(count))
            }
        }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    }

    func testExistingDialogCreatesEachNamedProviderWithoutLosingItsInstance() async throws {
        var submitted: [[String: Any]] = []
        let model = model { request in
            XCTAssertEqual(request.url?.path, "/api/v1/sessions")
            submitted.append(self.body(request))
            return (200, self.created)
        }
        for provider in ["acp", "opencode"] {
            _ = await model.handle("openNewSessionModal")
            let modal = try XCTUnwrap(model.modal)
            XCTAssertEqual(modal.agents.map(\.provider), ["claude", "acp:same", "opencode:same"])
            XCTAssertEqual(modal.currentDir, "/repo")
            _ = await model.handle("selectNewSessionAgent", payload: ["provider": "\(provider):same"])
            let session = await model.handle("createNewSession", payload: ["permissionPreset": "safe"])
            XCTAssertEqual(session?.id, "new-session")
            XCTAssertNil(model.modal)
            XCTAssertEqual(submitted.last?["hostId"] as? String, "local")
            XCTAssertEqual(submitted.last?["provider"] as? String, provider)
            XCTAssertEqual(submitted.last?["providerInstanceId"] as? String, "same")
            XCTAssertEqual(submitted.last?["permissionPreset"] as? String, "safe")
            XCTAssertEqual(submitted.last?["target"] as? [String: String], ["kind": "directory", "path": "/repo"])
        }
    }

    func testHostSwitchDoesNotOfferLocalInstancesAndCreationErrorsStayVisible() async throws {
        let model = model { request in
            let body = self.body(request)
            XCTAssertEqual(body["hostId"] as? String, "remote")
            XCTAssertEqual(body["provider"] as? String, "claude")
            XCTAssertNil(body["providerInstanceId"])
            XCTAssertEqual(body["target"] as? [String: String], ["kind": "directory", "path": "/remote"])
            return (422, #"{"error":{"message":"Remote agent unavailable"}}"#)
        }
        _ = await model.handle("openNewSessionModal")
        _ = await model.handle("selectNewSessionHost", payload: ["hostId": "remote"])
        XCTAssertEqual(model.modal?.agents.map(\.provider), ["claude"])
        let created = await model.handle("createNewSession")
        XCTAssertNil(created)
        XCTAssertEqual(model.modal?.selectedHostId, "remote")
        XCTAssertFalse(model.modal?.loading ?? true)
        XCTAssertTrue(model.modal?.error?.contains("Remote agent unavailable") == true)
    }

    func testWorktreeIntentPreservesRepositoryBranchesAndPermissionChoice() async throws {
        let model = model { request in
            let body = self.body(request)
            XCTAssertEqual(body["target"] as? [String: String], ["kind": "worktree", "repo": "/repo", "baseBranch": "main", "branchName": "feature/native"])
            XCTAssertEqual(body["permissionPreset"] as? String, "yolo")
            return (200, self.created)
        }
        _ = await model.handle("openNewSessionModal")
        _ = await model.handle("setNewSessionTargetKind", payload: ["targetKind": "worktree"])
        _ = await model.handle("loadNewSessionWorktrees", payload: ["repoPath": "/repo"])
        XCTAssertEqual(model.modal?.baseBranch, "main")
        XCTAssertEqual(model.modal?.worktrees.count, 1)
        let created = await model.handle("createNewSession", payload: ["branchName": "feature/native", "permissionPreset": "yolo"])
        XCTAssertEqual(created?.id, "new-session")
    }

    func testDirectoryBrowseAndMkdirUseTheSelectedMachineAndReturnedPath() async throws {
        let model = model { request in
            let body = self.body(request)
            if request.url?.path.hasSuffix("/fs/mkdir") == true {
                XCTAssertEqual(body["parentPath"] as? String, "/repo/child")
                XCTAssertEqual(body["name"] as? String, "new & folder")
                return (200, #"{"entry":{"path":"/repo/child/new & folder"}}"#)
            }
            XCTAssertEqual(body["target"] as? [String: String], ["kind": "directory", "path": "/repo/child/new & folder"])
            return (200, self.created)
        }
        _ = await model.handle("openNewSessionModal")
        _ = await model.handle("browseNewSessionDir", payload: ["path": "/repo/child"])
        XCTAssertEqual(model.modal?.currentDir, "/repo/child")
        _ = await model.handle("mkdirNewSessionDir", payload: ["name": "new & folder"])
        XCTAssertEqual(model.modal?.currentDir, "/repo/child/new & folder")
        let created = await model.handle("createNewSession")
        XCTAssertEqual(created?.id, "new-session")
    }

}
