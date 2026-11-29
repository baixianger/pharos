import PharosDemoData
import SwiftUI

struct MemberDetailView: View {
    let member: DemoMember

    var body: some View {
        List {
            Section {
                LabeledContent(String(localized: "member.name"), value: member.displayName)
                LabeledContent(String(localized: "member.role"), value: member.role)
                if let model = member.model {
                    LabeledContent(String(localized: "member.model"), value: model)
                }
                HStack {
                    Text(String(localized: "member.status"))
                    Spacer()
                    StatusDot(status: member.status)
                    Text(member.status.rawValue)
                        .foregroundStyle(.secondary)
                }
                if let fill = member.contextFill {
                    HStack {
                        Text(String(localized: "member.context"))
                        Spacer()
                        ContextRing(fill: fill)
                            .frame(width: 28, height: 28)
                        Text("\(Int(fill * 100))%")
                            .foregroundStyle(.secondary)
                    }
                }
            }
            Section(String(localized: "session.task")) {
                Text(String(localized: "session.tools.placeholder"))
                    .foregroundStyle(.secondary)
            }
            Section(String(localized: "session.tools")) {
                Text(String(localized: "session.tools.placeholder"))
                    .foregroundStyle(.secondary)
            }
        }
        .navigationTitle(String(localized: "member.title"))
    }
}
