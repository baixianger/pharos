import SwiftUI
import PharosClientKit

struct ContentView: View {
    @State private var clientService: (any PharosClientService)?

    var body: some View {
        Group {
            if let service = clientService {
                PharosMainShellView(clientService: service)
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 920, minHeight: 600)
        .task {
            if clientService == nil {
                clientService = PharosClientBackend.makeHTTPClient()
            }
        }
    }
}
