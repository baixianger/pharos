import SwiftUI

struct SignInView: View {
    @Environment(AppModel.self) private var appModel
    @State private var serverURL: String = "http://127.0.0.1:8788"

    var body: some View {
        NavigationStack {
            Form {
                Section(String(localized: "signIn.server")) {
                    TextField(String(localized: "signIn.server.placeholder"), text: $serverURL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                }
                Section {
                    Button(String(localized: "signIn.continueDemo")) {
                        appModel.serverURLString = serverURL
                        appModel.signInDemo()
                    }
                    .fontWeight(.semibold)
                } footer: {
                    Text(String(localized: "signIn.demoFooter"))
                }
            }
            .navigationTitle(String(localized: "signIn.title"))
        }
    }
}
