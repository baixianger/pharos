import PharosAPI
import SwiftUI

@main
struct PharosIOSApp: App {
    @State private var appModel = AppModel()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(appModel)
                .task {
                    if appModel.isSignedIn {
                        await appModel.reloadAll()
                        let args = ProcessInfo.processInfo.arguments
                        if args.contains("-PharosOpenRightDrawer") {
                            let channelId = appModel.lastChannelId ?? appModel.channels.first?.id ?? "ch_demo"
                            if case .none = appModel.rightContent {
                                appModel.rightContent = .superAgent(channelId: channelId)
                            }
                            appModel.leftOpen = false
                            appModel.rightOpen = true
                        } else if args.contains("-PharosOpenLeftDrawer") {
                            appModel.rightOpen = false
                            appModel.leftOpen = true
                        }
                    }
                }
        }
    }
}
