import Foundation
import Observation
import PharosDemoData

@Observable
@MainActor
final class AppModel {
    var isSignedIn: Bool = false
    var serverURLString: String = "http://127.0.0.1:8788"
    var usesDemoData: Bool = true
    var data: any PharosDataProviding

    init(data: (any PharosDataProviding)? = nil) {
        self.data = data ?? DemoDataRepository()
    }

    func signInDemo() {
        usesDemoData = true
        isSignedIn = true
    }

    func signOut() {
        isSignedIn = false
    }
}
