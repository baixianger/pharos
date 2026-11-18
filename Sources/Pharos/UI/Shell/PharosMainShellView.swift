import SwiftUI
import PharosClientKit
#if canImport(WidgetKit)
import WidgetKit
#endif

/// Native owner of workspace selection and actions. WebKit renders the view state.
public struct PharosMainShellView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openSettings) private var openSettings
    @State private var selectedTab: NavigationTab = .sessions
    @State private var selectedSessionId: String?
    @State private var selectedMachineId: String?

    @State private var sessions: [ClientSessionSummary] = []
    @State private var hosts: [ClientHostDescriptor] = []
    @State private var machineUsage: ClientMachineUsageSnapshot?
    @State private var machineUsageRefreshing = false
    @State private var refreshingMachineId: String?
    @State private var machineRequestGeneration = 0
    @State private var machineSessionsSnapshot: ClientMachineSessionsSnapshot?
    @State private var machineSessionFilter = "all"
    @State private var machineResumeHint: String?
    @State private var inventoryIssues: [ClientSessionInventoryIssue] = []
    @State private var chatWorkspace: ChannelWorkspaceViewModel
    @State private var session: SessionConversationViewModel?
    @State private var rosterMembers: [String: ClientMemberDetail] = [:]
    @AppStorage("pharos.workspaceAvatarOverrides", store: PharosPrefs.shared) private var avatarOverrides = Data()
    /// Persisted human identity (`GET /api/v1/members/human`): the row-identity
    /// fallback whenever no per-row override exists.
    @State private var humanIdentity: WorkspaceWebState.Avatar?
    @State private var actionError: String?
    /// Actionable guidance for a failed background load (wrong local app on the
    /// default port, stale process, contract mismatch). Kept separate from
    /// action errors so a recovery poll cannot erase an action failure.
    @State private var backgroundError: String?
    @State private var submissionResults: [String: WorkspaceWebState.SubmissionResult] = [:]
    @State private var serverQuestions: [JSONValue] = []
    @State private var serverQuestionFailures: [String: Int] = [:]
    @State private var serverQuestionsRevision = 0
    @State private var sessionQueue: [ClientSessionQueueItem]?
    @State private var sessionQueueOwner: String?
    @StateObject private var sessionCreation: SessionCreationViewModel

    public let clientService: PharosClientService

    public init(clientService: PharosClientService = HttpPharosClientService()) {
        self.clientService = clientService
        _chatWorkspace = State(initialValue: ChannelWorkspaceViewModel(clientService: clientService))
        _sessionCreation = StateObject(wrappedValue: SessionCreationViewModel(clientService: clientService))
    }

    public var body: some View {
        WorkspaceWebView(state: webState, onAction: handleAction,
                         serverURL: WorkspaceWebView.serverPageURL(for: clientService))
            .ignoresSafeArea(.container, edges: .top)
            .frame(minWidth: PharosDesignTokens.Layout.minWindowWidth,
                   minHeight: PharosDesignTokens.Layout.minWindowHeight)
            .task {
                while !Task.isCancelled {
                    do {
                        sessions = try await clientService.fetchSessions()
                        backgroundError = nil
                    } catch { backgroundError = await backgroundErrorText(error) }
                    if let fetchedHosts = try? await clientService.fetchHosts() {
                        hosts = fetchedHosts
                    }
                    inventoryIssues = await clientService.fetchSessionInventoryIssues()
                    if selectedSessionId == nil { selectedSessionId = sessions.first?.id }
                    if selectedMachineId == nil || !(selectedMachineId.map(machineIDs.contains) ?? false) {
                        selectedMachineId = machineIDs.first
                    }
                    try? await Task.sleep(for: .seconds(10))
                }
            }
            .task {
                while !Task.isCancelled {
                    do {
                        try await chatWorkspace.refreshNavigation()
                        backgroundError = nil
                    } catch { backgroundError = await backgroundErrorText(error) }
                    try? await Task.sleep(for: .seconds(5))
                }
            }
            .task { await loadHumanIdentity() }
            .task {
                let stream = clientService.events()
                await refreshServerQuestions()
                for await event in stream {
                    guard !Task.isCancelled else { break }
                    if case .questionsChanged = event { await refreshServerQuestions() }
                }
            }
            .task(id: selectedSessionId) { await loadSession() }
            .task(id: selectedSessionId) {
                guard let id = selectedSessionId else { sessionQueue = nil; sessionQueueOwner = nil; return }
                do {
                    let items = try await clientService.fetchSessionQueue(sessionId: id)
                    guard !Task.isCancelled, selectedSessionId == id else { return }
                    sessionQueue = items
                    sessionQueueOwner = id
                } catch {
                    guard !Task.isCancelled, selectedSessionId == id else { return }
                    sessionQueue = nil
                    sessionQueueOwner = nil
                    actionError = describe(error)
                }
            }
            .task(id: tabID + (chatWorkspace.selectedConversation?.selectionKey ?? "")) {
                guard selectedTab == .channels else { chatWorkspace.deactivate(); return }
                await chatWorkspace.activateSelected()
            }
            .task(id: selectedMachineId) {
                guard selectedTab == .machines else { return }
                guard let selectedMachineId else {
                    machineUsage = nil
                    machineSessionsSnapshot = nil
                    return
                }
                await loadMachineData(for: selectedMachineId)
            }
            .task(id: selectedTab) {
                if selectedTab == .machines, let selectedMachineId {
                    await loadMachineData(for: selectedMachineId)
                }
            }
            .task(id: rosterMemberIDs) { await loadRosterMembers() }
    }

    private func refreshServerQuestions() async {
        serverQuestionsRevision += 1
        let revision = serverQuestionsRevision
        do {
            let questions = try await clientService.fetchServerQuestions()
            if revision == serverQuestionsRevision {
                serverQuestions = questions
                let ids = Set(questions.compactMap { $0.objectValue?["requestId"]?.stringValue })
                serverQuestionFailures = serverQuestionFailures.filter { ids.contains($0.key) }
            }
        } catch {
            if revision == serverQuestionsRevision { actionError = describe(error) }
        }
    }

    private var tabID: String { selectedTab.rawValue.lowercased() }

    private var machineIDs: [String] {
        var seen = Set<String>()
        var ordered: [String] = []
        let sortedHosts = hosts.sorted {
            if $0.isThisHost != $1.isThisHost { return $0.isThisHost }
            return $0.hostId < $1.hostId
        }
        for host in sortedHosts where seen.insert(host.hostId).inserted {
            ordered.append(host.hostId)
        }
        for id in sessions.map(\.machineId).sorted() where seen.insert(id).inserted {
            ordered.append(id)
        }
        return ordered
    }

    private var selection: String? {
        switch selectedTab {
        case .sessions: selectedSessionId
        case .channels: chatWorkspace.selectedConversation?.selectionKey
        case .machines: selectedMachineId
        }
    }

    private func avatarKey(id: String) -> String { tabID + ":" + id }

    private var avatars: [String: WorkspaceWebState.Avatar] {
        (try? JSONDecoder().decode([String: WorkspaceWebState.Avatar].self, from: avatarOverrides)) ?? [:]
    }

    private var rows: [WorkspaceWebState.Row] {
        let overrides = avatars
        let fallbackIdentity = humanIdentity
        func row(id: String, title: String, subtitle: String, seed: String, legacyID: String? = nil) -> WorkspaceWebState.Row {
            let identity = overrides[avatarKey(id: id)]
                ?? legacyID.flatMap { overrides[avatarKey(id: $0)] }
                ?? fallbackIdentity
                ?? .init(seed: seed)
            return .init(id: id, title: title, subtitle: subtitle, identity: identity)
        }
        switch selectedTab {
        case .sessions:
            return sessions.map { session in
                let status = session.inventoryStale == true ? "Inventory unavailable · last known" : (session.latestMessagePreview ?? session.agentType)
                let subtitle = session.connectionRoute.map { "\($0.uppercased()) · \(status)" } ?? status
                return row(id: session.id, title: session.title, subtitle: subtitle, seed: session.avatarSeed)
            }
        case .channels:
            return chatWorkspace.visibleConversations.map { scope in
                let channel = chatWorkspace.channels.first { $0.channelId == scope.channelId }
                let child = chatWorkspace.children[scope.channelId]?.first { $0.conversation == scope }
                var result = row(id: scope.selectionKey, title: child?.title ?? channel?.title ?? "Channel", subtitle: "", seed: scope.selectionKey)
                result.conversation = scope
                result.depth = scope.threadId == nil ? 0 : 1
                result.unreadCount = child?.unreadCount ?? channel?.unreadCount ?? 0
                result.childCount = scope.threadId == nil ? (chatWorkspace.children[scope.channelId]?.count ?? 0) : 0
                result.status = child?.status.rawValue ?? "open"
                let ids = ["human"] + (child?.participantIds ?? channel?.memberIds ?? []).filter { $0 != "human" }
                result.members = Array(NSOrderedSet(array: ids)).compactMap { raw in
                    guard let id = raw as? String else { return nil }
                    let member = rosterMembers[id]
                    return WorkspaceWebState.RosterAvatar(id: id, name: member?.displayName ?? member?.name ?? id,
                        identity: id == "human" ? (fallbackIdentity ?? .init(seed: "human")) : rosterIdentity(for: member, seed: member?.sessionId ?? id))
                }
                return result
            }
        case .machines:
            return machineIDs.map { machineId in
                let host = hosts.first { $0.hostId == machineId }
                let title = host?.displayName ?? machineId
                let count = (selectedMachineId == machineId && machineSessionsSnapshot?.machineId == machineId
                    ? machineSessionsSnapshot?.sessions.count
                    : nil)
                    ?? sessions.filter { $0.machineId == machineId }.count
                var parts: [String] = []
                if host?.isThisHost == true { parts.append("This machine") }
                if host?.reachable == false { parts.append("Offline") }
                parts.append("\(count) \(count == 1 ? "session" : "sessions")")
                return row(id: machineId, title: title,
                           subtitle: parts.joined(separator: " · "),
                           seed: machineId)
            }
        }
    }

    /// Persisted member avatar settings win over the seeded identity, so a
    /// roster avatar the user customised renders the same everywhere.
    private func rosterIdentity(for member: ClientMemberDetail?, seed: String) -> WorkspaceWebState.Avatar {
        if let shape = member?.avatarShape, let color = member?.avatarColor,
           WorkspaceWebState.Avatar.shapes.contains(shape),
           WorkspaceWebState.Avatar.colors.contains(color) {
            return .init(shape: shape, color: color)
        }
        return .init(seed: seed)
    }

    private var activeSession: ClientSessionSummary? { sessions.first { $0.id == selectedSessionId } }

    private var rosterMemberIDs: [String] {
        guard selectedTab == .channels else { return [] }
        return Set(chatWorkspace.channels.flatMap(\.memberIds).filter { $0 != "human" }).sorted()
    }

    private func loadRosterMembers() async {
        var loaded = rosterMembers
        for id in rosterMemberIDs {
            guard !Task.isCancelled else { return }
            if let detail = try? await clientService.fetchMemberDetail(name: id) { loaded[id] = detail }
        }
        if !Task.isCancelled { rosterMembers = loaded }
    }

    private var details: WorkspaceWebState.Details? {
        if selectedTab == .machines, let selectedMachineId {
            let host = hosts.first { $0.hostId == selectedMachineId }
            let platformLabel = [host?.platform, host?.arch].compactMap { $0 }.joined(separator: "/")
            return .init(
                host: host?.displayName ?? selectedMachineId,
                status: (host?.reachable ?? true) ? "online" : "offline",
                workspace: host?.hostname ?? platformLabel
            )
        }
        guard selectedTab == .sessions, let activeSession else { return nil }
        let configuration = session?.sessionId == activeSession.id ? session?.configuration : nil
        return WorkspaceWebState.details(for: activeSession, configuration: configuration)
    }

    private var activeMachineSessions: [ClientSessionSummary] {
        guard let selection = selectedMachineId else { return [] }
        if machineSessionsSnapshot?.machineId == selection,
           let snapshotSessions = machineSessionsSnapshot?.sessions {
            return snapshotSessions
        }
        return sessions.filter { $0.machineId == selection }
    }

    private var webState: WorkspaceWebState {
        let rows = rows
        let row = rows.first { $0.id == selection }
        let sessionViewModel = selectedTab == .sessions && session?.sessionId == selection ? session : nil
        let activeChat = selectedTab == .channels ? chatWorkspace.selectedModel : nil
        let chatScope = selectedTab == .channels ? chatWorkspace.selectedConversation : nil
        let parentMembers = chatScope.flatMap { chatWorkspace.models[.channel(channelId: $0.channelId)] }?.rosterMembers
            ?? (chatScope.flatMap { scope in chatWorkspace.channels.first { $0.channelId == scope.channelId } }?.memberIds.compactMap { rosterMembers[$0] } ?? [])
        var combinedSubmissions = submissionResults
        for (key, result) in chatWorkspace.submissionResults { combinedSubmissions[key] = .init(requestID: result.requestID, accepted: result.accepted, conversation: result.conversation, messageId: result.messageId, receipt: result.receipt) }
        let machineSessions = selectedTab == .machines ? activeMachineSessions : []
        let configuration = sessionViewModel?.configuration
        let activity = switch (sessionViewModel?.activeApproval != nil, sessionViewModel?.isTurnInProgress == true) {
        case (true, _): "waiting"
        case (_, true): "working"
        default: "idle"
        }
        let matchesSelectedMachine = selectedTab == .machines && selection != nil
        return WorkspaceWebState(
            tab: tabID, selection: selection, title: row?.title ?? selectedTab.rawValue,
            theme: colorScheme == .dark ? "dark" : "light", rows: rows,
            identity: row?.identity ?? humanIdentity ?? .init(shape: "sphere", color: "black"), activity: activity,
            canSend: selectedTab == .sessions ? (sessionViewModel != nil && sessionViewModel?.isLoadingHistory == false) : (selectedTab == .channels && activeChat?.canSend == true),
            detail: details,
            turns: sessionViewModel?.turns ?? [], streamingText: sessionViewModel?.liveStreamingText ?? "",
            reasoningText: sessionViewModel?.liveReasoningText ?? "", tools: sessionViewModel?.liveTools ?? [],
            approval: sessionViewModel?.activeApproval, question: sessionViewModel?.activeQuestion, serverQuestions: serverQuestions, serverQuestionFailures: serverQuestionFailures, goal: sessionViewModel?.goal, todos: sessionViewModel?.todos ?? [],
            // A notice is only honest when a Session is actually selected; an
            // empty workspace publishes no configuration controls at all.
            sessionConfiguration: selectedTab == .sessions && sessionViewModel != nil
                ? WorkspaceWebState.sessionConfigurationControls(
                    configuration: configuration,
                    configurationLoadFailed: sessionViewModel?.configurationLoadFailed ?? false)
                : [],
            capabilities: WorkspaceWebState.capabilities(from: configuration),
            supportsTextAttachments: configuration?.capabilities.attachments == true,
            configurationInFlight: sessionViewModel?.configurationInFlight ?? false,
            inventoryIssues: inventoryIssues, commandResult: sessionViewModel?.commandResult, submissionResults: combinedSubmissions,
            sessionQueue: selectedTab == .sessions && sessionQueueOwner == selection ? sessionQueue : nil,
            projectSessions: machineSessions.map(WorkspaceWebState.ProjectSession.init),
            projectInventoryLoaded: selectedTab != .machines || machineSessionsSnapshot?.machineId == selection || !sessions.isEmpty,
            conversation: chatScope,
            chatThread: activeChat?.threadSummary,
            chatRecipients: (chatScope?.threadId == nil ? (activeChat?.rosterMembers ?? []) : parentMembers).map(WorkspaceWebState.Member.init),
            chatSuperAgent: activeChat?.superAgent,
            channelBindings: activeChat?.bindings ?? [],
            channelKanbanCards: chatScope.flatMap { chatWorkspace.kanbanCards[$0.channelId] } ?? [],
            channelJoinPrompt: chatScope.flatMap { chatWorkspace.joinPrompts[$0] },
            canBindChannelSession: selectedTab == .channels && activeChat != nil,
            channelBindingInFlight: chatScope.map { chatWorkspace.bindingInFlight.contains($0) } ?? false,
            channelSuperAgentInFlight: chatScope.map { chatWorkspace.superAgentInFlight.contains($0) } ?? false,
            channelBindingCandidates: sessions.filter { candidate in !(activeChat?.bindings.contains { $0.sessionId == candidate.sessionId } ?? false) }.map(WorkspaceWebState.ProjectSession.init),
            availableChannelSessions: sessions.map(WorkspaceWebState.ProjectSession.init),
            collapsedChannels: chatWorkspace.collapsedChannels.sorted(),
            newChannelModal: chatWorkspace.newChannelModal,
            superAgentSubmissionResults: chatWorkspace.superAgentSubmissionResults,
            messages: activeChat?.messages ?? [],
            members: (activeChat?.rosterMembers ?? []).map(WorkspaceWebState.Member.init),
            // A background navigation error must not hide a failed prompt or
            // command in the conversation the user is actively working in.
            error: (sessionViewModel?.activeError ?? activeChat?.activeError ?? (selectedTab == .channels ? chatWorkspace.activeError : nil)).map(describe)
                ?? actionError ?? backgroundError,
            machineUsage: matchesSelectedMachine && machineUsage?.machineId == selection ? machineUsage : nil,
            machineUsageRefreshing: selectedTab == .machines && refreshingMachineId == selection,
            machineInventoryStale: matchesSelectedMachine && machineSessionsSnapshot?.machineId == selection
                ? (machineSessionsSnapshot?.inventoryStale ?? false)
                : false,
            machineStaleProviders: matchesSelectedMachine && machineSessionsSnapshot?.machineId == selection
                ? (machineSessionsSnapshot?.staleProviders ?? [])
                : [],
            machineSessionFilter: machineSessionFilter,
            machineResumeHint: selectedTab == .machines ? machineResumeHint : nil,
            newSessionModal: sessionCreation.modal
        )
    }

    private func loadMachineData(for machineId: String) async {
        guard refreshingMachineId != machineId else { return }
        machineRequestGeneration += 1
        let generation = machineRequestGeneration
        async let fetchedUsage = try? clientService.fetchMachineUsage(machineId: machineId)
        async let fetchedSessions = try? clientService.fetchMachineSessions(machineId: machineId)
        let (usage, sessionsSnap) = await (fetchedUsage, fetchedSessions)
        guard !Task.isCancelled, selectedMachineId == machineId, generation == machineRequestGeneration else { return }
        if let usage {
            machineUsage = usage
            persistQuotaSnapshot(usage)
        }
        if let sessionsSnap {
            machineSessionsSnapshot = sessionsSnap
        }
    }

    private func persistQuotaSnapshot(_ usage: ClientMachineUsageSnapshot) {
        try? QuotaSnapshotStore.save(usage.asQuotaSnapshot())
        #if canImport(WidgetKit)
        if Bundle.main.bundleURL.pathExtension == "app" {
            WidgetCenter.shared.reloadAllTimelines()
        }
        #endif
    }

    private func loadSession() async {
        guard let activeSession else { session = nil; return }
        let viewModel = SessionConversationViewModel(sessionId: activeSession.id, clientService: clientService)
        session = viewModel
        await viewModel.loadHistory()
    }

    private func loadHumanIdentity() async {
        guard !Task.isCancelled,
              let member = try? await clientService.fetchMemberDetail(name: "human"),
              let shape = member.avatarShape, let color = member.avatarColor,
              WorkspaceWebState.Avatar.shapes.contains(shape),
              WorkspaceWebState.Avatar.colors.contains(color) else { return }
        humanIdentity = .init(shape: shape, color: color)
    }

    private func handleAction(_ action: String, _ payload: [String: Any]) {
        let chatActions: Set<String> = ["openNewChannelModal", "closeNewChannelModal", "toggleNewChannelSession", "createNewChannel", "openNewThreadModal", "toggleChannel", "assignThread", "archiveThread", "reopenThread", "bindChannelSession", "unbindChannelSession", "dispatchSuperAgent", "setChannelSuperAgent", "copyChannelJoinPrompt", "reconcileChannelDelivery", "createKanbanCard", "updateKanbanCard", "deleteKanbanCard", "bindChannelGitHubRepo", "unbindChannelGitHubRepo"]
        if chatActions.contains(action) || (action == "send" && (payload["conversation"] != nil || payload["tab"] as? String == "channels")) {
            let availableSessions = sessions
            Task {
                if let text = await chatWorkspace.handle(action, payload: payload, sessions: availableSessions) {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(text, forType: .string)
                }
                if action == "createNewChannel", chatWorkspace.newChannelModal == nil { selectedTab = .channels }
            }
            return
        }
        switch action {
        case "openNewSessionModal", "closeNewSessionModal", "selectNewSessionHost", "selectNewSessionAgent",
             "setNewSessionTargetKind", "browseNewSessionDir", "mkdirNewSessionDir", "loadNewSessionWorktrees", "createNewSession":
            Task {
                if let created = await sessionCreation.handle(action, payload: payload) {
                    sessions.removeAll { $0.id == created.id }
                    sessions.insert(created, at: 0)
                    selectedSessionId = created.id
                    selectedTab = .sessions
                    actionError = nil
                }
            }
        case "settings": openSettings()
        case "selectTab":
            if let tab = NavigationTab.enabledCases.first(where: { $0.rawValue.lowercased() == payload["tab"] as? String }) {
                selectedTab = tab
                machineResumeHint = nil
                actionError = nil
            }
        case "selectRow":
            guard payload["tab"] as? String == tabID, let id = payload["id"] as? String,
                  rows.contains(where: { $0.id == id }) else { return }
            switch selectedTab {
            case .sessions: selectedSessionId = id
            case .channels:
                Task { await chatWorkspace.handle("selectRow", payload: payload, sessions: sessions) }
            case .machines:
                selectedMachineId = id
                machineResumeHint = nil
            }
            actionError = nil
        case "resolveApproval":
            guard selectedTab == .sessions, let session, session.sessionId == selection,
                  let request = session.activeApproval, request.sessionId == payload["sessionId"] as? String,
                  request.approvalId == payload["approvalId"] as? String,
                  let rawChoice = payload["choice"] as? String, let choice = ApprovalChoice(rawValue: rawChoice) else { return }
            let answers = payload["answers"] as? [String: [String]]
            Task { await session.resolveApproval(decision: .init(choice: choice, answers: answers)) }
        case "resolveQuestion", "dismissStaleQuestion", "openQuestionExternal":
            if let scope = payload["scope"] as? [String: Any], scope["kind"] as? String == "server" {
                guard let requestId = payload["requestId"] as? String,
                      serverQuestions.contains(where: { $0.objectValue?["requestId"]?.stringValue == requestId }) else { return }
                Task {
                    do {
                        if action == "resolveQuestion" {
                            try await clientService.resolveServerQuestion(requestId: requestId, choice: payload["choice"] as? String ?? "allowed_once", answers: payload["answers"] as? [String: [String]] ?? [:])
                        } else if action == "dismissStaleQuestion" {
                            try await clientService.dismissServerQuestion(requestId: requestId)
                        } else if let fieldId = payload["fieldId"] as? String {
                            let raw = try await clientService.fetchServerQuestionExternalURL(requestId: requestId, fieldId: fieldId)
                            guard let url = URL(string: raw), ["http", "https"].contains(url.scheme?.lowercased() ?? "") else { throw PharosClientError.operationFailed("Invalid external link") }
                            Links.open(raw)
                        }
                        await refreshServerQuestions()
                    } catch {
                        serverQuestionFailures[requestId, default: 0] += 1
                        actionError = describe(error)
                    }
                }
                return
            }
            guard selectedTab == .sessions, let session, session.sessionId == selection,
                  session.sessionId == payload["sessionId"] as? String,
                  let requestId = payload["requestId"] as? String,
                  session.activeQuestion?.objectValue?["requestId"]?.stringValue == requestId else { return }
            Task {
                do {
                    if action == "resolveQuestion" {
                        try await clientService.resolveSessionQuestion(sessionId: session.sessionId, requestId: requestId,
                            choice: payload["choice"] as? String ?? "allowed_once", answers: payload["answers"] as? [String:[String]] ?? [:])
                        await session.refreshQuestion()
                    } else if action == "dismissStaleQuestion" {
                        try await clientService.dismissSessionQuestion(sessionId: session.sessionId, requestId: requestId)
                        await session.refreshQuestion()
                    } else if let fieldId = payload["fieldId"] as? String {
                        let raw = try await clientService.fetchQuestionExternalURL(sessionId: session.sessionId, requestId: requestId, fieldId: fieldId)
                        guard let url = URL(string: raw), ["http", "https"].contains(url.scheme?.lowercased() ?? "") else { throw PharosClientError.operationFailed("Invalid external link") }
                        Links.open(raw)
                    }
                } catch { actionError = describe(error) }
            }
        case "setMachineSessionFilter":
            guard selectedTab == .machines, let filter = payload["filter"] as? String else { return }
            machineSessionFilter = ["all", "live", "discovered"].contains(filter) ? filter : "all"
        case "refreshMachineUsage":
            guard selectedTab == .machines, let id = selectedMachineId,
                  payload["id"] as? String == id, !machineUsageRefreshing else { return }
            machineRequestGeneration += 1
            let generation = machineRequestGeneration
            machineUsageRefreshing = true
            refreshingMachineId = id
            Task {
                defer { machineUsageRefreshing = false; refreshingMachineId = nil }
                do {
                    let usage = try await clientService.fetchMachineUsage(machineId: id, refresh: true)
                    guard selectedTab == .machines, selectedMachineId == id,
                          generation == machineRequestGeneration else { return }
                    machineUsage = usage
                    persistQuotaSnapshot(usage)
                    actionError = nil
                } catch {
                    if selectedTab == .machines, selectedMachineId == id { actionError = describe(error) }
                }
            }
        case "openProjectSession":
            guard selectedTab == .machines,
                  let id = payload["sessionId"] as? String else { return }
            let provenance = payload["provenance"] as? String
            if provenance != "discovered", sessions.contains(where: { $0.id == id }) {
                selectedSessionId = id
                selectedTab = .sessions
                machineResumeHint = nil
                actionError = nil
            } else {
                let payloadCmd = (payload["resumeCommand"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                let rowCmd = activeMachineSessions.first(where: { $0.id == id })?.resumeCommand
                machineResumeHint = payloadCmd ?? rowCmd ?? "Session \(id) is historical on this machine."
            }
        case "dismissError":
            guard payload["tab"] as? String == tabID else { return }
            actionError = nil
            backgroundError = nil
            if selectedTab == .sessions { session?.dismissError() }
            if selectedTab == .channels { chatWorkspace.selectedModel?.dismissError(); chatWorkspace.activeError = nil }
        case "enqueueSessionPrompt", "updateSessionQueueItem", "deleteSessionQueueItem", "drainSessionQueue", "reconcileSessionQueueItem":
            guard selectedTab == .sessions, let id = payload["id"] as? String, id == selection else { return }
            handleConversationAction(action, id: id, payload: payload)
        default:
            guard payload["tab"] as? String == tabID, let id = payload["id"] as? String, id == selection else { return }
            handleConversationAction(action, id: id, payload: payload)
        }
    }

    private func handleConversationAction(_ action: String, id: String, payload: [String: Any]) {
        switch action {
        case "enqueueSessionPrompt", "updateSessionQueueItem", "deleteSessionQueueItem", "drainSessionQueue":
            guard selectedTab == .sessions, selectedSessionId == id else { return }
            Task {
                do {
                    let items: [ClientSessionQueueItem]
                    if action == "enqueueSessionPrompt", let text = payload["text"] as? String {
                        items = try await clientService.enqueueSessionPrompt(sessionId: id, text: text)
                    } else if action == "updateSessionQueueItem", let itemId = payload["itemId"] as? String {
                        let reorder = (payload["action"] as? String).flatMap(ClientSessionQueueReorderAction.init(rawValue:))
                        items = try await clientService.updateSessionQueueItem(sessionId: id, itemId: itemId, text: payload["text"] as? String, action: reorder)
                    } else if action == "deleteSessionQueueItem", let itemId = payload["itemId"] as? String {
                        items = try await clientService.deleteSessionQueueItem(sessionId: id, itemId: itemId)
                    } else if action == "drainSessionQueue" {
                        items = try await clientService.drainSessionQueue(sessionId: id)
                    } else if action == "reconcileSessionQueueItem", let itemId = payload["itemId"] as? String, let resolution = payload["resolution"] as? String {
                        items = try await clientService.reconcileSessionQueueItem(sessionId: id, itemId: itemId, resolution: resolution)
                    } else { return }
                    if action == "enqueueSessionPrompt", let requestID = payload["requestID"] as? String {
                        submissionResults[id] = .init(requestID: requestID, accepted: true)
                    }
                    guard selectedSessionId == id else { return }
                    sessionQueue = items
                    sessionQueueOwner = id
                    actionError = nil
                } catch {
                    if action == "enqueueSessionPrompt", let requestID = payload["requestID"] as? String {
                        submissionResults[id] = .init(requestID: requestID, accepted: false)
                    }
                    if selectedSessionId == id { actionError = describe(error) }
                }
            }
        case "send":
            guard let text = payload["text"] as? String else { return }
            if selectedTab == .sessions, let session, session.sessionId == id {
                let requestID = payload["requestID"] as? String
                func rejectAttachment(_ message: String) {
                    actionError = message
                    if let requestID { submissionResults[id] = .init(requestID: requestID, accepted: false) }
                }
                let rawFiles = payload["files"] as? [[String: String]] ?? []
                guard rawFiles.count <= 5 else { rejectAttachment("Select at most five files"); return }
                var files: [SessionFileUpload] = []
                for file in rawFiles {
                    guard let name = file["name"], !name.isEmpty, let encoded = file["data"],
                          encoded.utf8.count <= 14_000_000, let data = Data(base64Encoded: encoded) else {
                        rejectAttachment("Unable to read attachment"); return
                    }
                    files.append(.init(name: name, data: data))
                }
                guard files.reduce(0, { $0 + $1.data.count }) <= 10_000_000 else { rejectAttachment("Attachments exceed 10 MB"); return }
                Task {
                    let accepted = await session.sendPrompt(text: text, isSteer: payload["steer"] as? Bool == true, files: files, requestId: requestID ?? UUID().uuidString)
                    if let requestID { submissionResults[id] = .init(requestID: requestID, accepted: accepted) }
                }
            }
        case "sessionConfig", "model", "mode":
            guard selectedTab == .sessions, let session, session.sessionId == id,
                  let configId = action == "sessionConfig" ? payload["configId"] as? String : action,
                  let value = payload["value"] as? String, !value.isEmpty,
                  configurationFieldWritable(configId, in: session) else { return }
            Task { await session.setConfiguration(configId: configId, value: value) }
        case "stop", "revive":
            guard selectedTab == .sessions, let session, session.sessionId == id else { return }
            Task {
                do {
                    if action == "stop" {
                        try await clientService.stopSession(sessionId: id)
                    } else {
                        try await clientService.reviveSession(sessionId: id)
                    }
                    actionError = nil
                    await session.loadHistory()
                } catch { actionError = describe(error) }
            }
        case "avatar", "resetAvatar":
            let next: WorkspaceWebState.Avatar
            if action == "resetAvatar" {
                next = .init(shape: "sphere", color: "black")
            } else if let shape = payload["shape"] as? String,
                      let color = payload["color"] as? String,
                      WorkspaceWebState.Avatar.shapes.contains(shape),
                      WorkspaceWebState.Avatar.colors.contains(color) {
                next = .init(shape: shape, color: color)
            } else { return }
            // Immediate local rendering (per-row override map) plus the persisted
            // human identity that every un-overridden row falls back to.
            let key = avatarKey(id: id)
            let previousIdentity = humanIdentity
            let previousOverrides = avatarOverrides
            var overrides = avatars
            if action == "resetAvatar" {
                overrides.removeValue(forKey: key)
            } else {
                overrides[key] = next
            }
            if let encoded = try? JSONEncoder().encode(overrides) { avatarOverrides = encoded }
            humanIdentity = next
            Task {
                do {
                    try await clientService.setMemberAvatar(
                        name: "human",
                        avatar: .init(seed: "human",
                                      colorHex: next.lightHex,
                                      shape: next.shape,
                                      color: next.color)
                    )
                    actionError = nil
                } catch {
                    // No fake persistence: roll the optimistic render back unless a
                    // newer edit already superseded it, then surface the server error.
                    if humanIdentity == next {
                        humanIdentity = previousIdentity
                        avatarOverrides = previousOverrides
                    }
                    actionError = describe(error)
                }
            }
        default: break
        }
    }

    /// Writes are only attempted when the typed configuration view says the
    /// field is writable; the server still owns the final validation.
    private func configurationFieldWritable(_ configId: String, in session: SessionConversationViewModel) -> Bool {
        guard let configuration = session.configuration,
              configuration.supported, !configuration.readonly else { return false }
        let fields = configuration.supportedFields.isEmpty ? ["model", "mode"] : configuration.supportedFields
        return fields.contains(configId)
    }

    /// Background loads surface actionable backend guidance (wrong local app on
    /// the default port, stale process, contract mismatch) instead of a bare
    /// connection error.
    @MainActor
    private func backgroundErrorText(_ error: Error) async -> String {
        let baseURL = PharosClientBackend.configuration.baseURL
        guard let healthReporting = clientService as? BackendHealthReporting else {
            return describe(error)
        }
        let probe = await healthReporting.probeBackend()
        return WorkspaceWebState.backgroundError(error, baseURL: baseURL, probe: probe)
    }

    private func describe(_ error: Error) -> String {
        WorkspaceWebState.describe(error)
    }
}
