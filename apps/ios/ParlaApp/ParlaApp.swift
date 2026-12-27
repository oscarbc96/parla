import ParlaKit
import SwiftUI

@main
struct ParlaApp: App {
    init() {
        // No separator line or shadow under the status bar on pushed screens.
        let appearance = UINavigationBarAppearance()
        appearance.configureWithTransparentBackground()
        appearance.shadowColor = nil
        UINavigationBar.appearance().standardAppearance = appearance
        UINavigationBar.appearance().scrollEdgeAppearance = appearance
        UINavigationBar.appearance().compactAppearance = appearance
    }

    var body: some Scene {
        WindowGroup {
            RootView()
        }
    }
}

/// Where the first-run flow can go from Welcome.
enum Route: Hashable {
    case service
    case signIn(String)
    case pick(WorkspacePickerModel)
    case session(SessionModel)
    /// A conversation of that session.
    case conversation(SessionModel, ConversationModel)
    /// A thread of that session, over its conversation.
    case thread(SessionModel, ThreadModel)
    /// A person's profile of that session.
    case profile(SessionModel, ProfileModel)
    case signedIn([String])
}

/// What the app does for a tap, once the core has answered.
enum TapStep {
    /// Hand the address to the system.
    case openURL(URL)
    /// Show `conversation` of the session with this route stack, then jump to the message (a ts).
    case show(SessionModel, ConversationModel, path: [Route], jump: String?)
    /// Show `thread` over `conversation`; `jump` is a reply (a ts) for a thread
    /// already open (a new one takes it when it opens).
    case showThread(SessionModel, ConversationModel, ThreadModel, path: [Route], jump: String?)
    /// Show `profile` with this route stack.
    case showProfile(SessionModel, ProfileModel, path: [Route])
    /// The action names a saved workspace that is not shown: switch to it, then
    /// carry out the same action once it is open.
    case switchTo(WorkspaceEntry, TapAction)
    case none
}

/// The app's one sign-in service, its browser sheet and keychain, created the
/// first time the Sign in screen needs them.
@MainActor
final class SignInEnvironment {
    let host = SignInHost()
    private let keychain = KeychainStore()
    private var service: SignInService?

    func makeWebBridge() -> WebSignInBridging {
        WebSignInBridge { setup, events in
            // The bridge builds the page on the main thread.
            nonisolated(unsafe) let events = events
            return MainActor.assumeIsolated { WKWebPage(setup: setup, events: events) }
        }
    }

    func service(core: ParlaCore) throws -> SignInService {
        if let service { return service }
        let created = try core.signIn(host: host, keychain: keychain, webView: true)
        service = created
        return created
    }
}

/// Shows the animated brand intro while the core starts, then fades into the
/// first-run flow: Welcome, Choose service, Sign in and its result. The intro also covers the native launch screen, so the
/// splash is the same mark in both light and dark.
struct RootView: View {
    @State private var showingSplash = true
    @State private var core: ParlaCore?
    @State private var appearance: AppearanceModel?
    @State private var sections: SignInSections?
    @State private var failure: String?
    @State private var signIn = SignInEnvironment()
    @State private var sessions: SessionEnvironment?
    /// The sessions on the route stack, to end the ones that left it.
    @State private var shown: [SessionModel] = []
    /// The conversations on the route stack, to blur the ones that left it.
    @State private var openConversations: [OpenConversation] = []
    /// The threads on the route stack, to close the ones that left it.
    @State private var openThreads: [OpenThread] = []
    /// The profiles on the route stack, to close the ones that left it.
    @State private var openProfiles: [OpenProfile] = []
    /// Counts taps: a replay after a workspace switch only applies to the latest.
    @State private var tapGeneration = 0
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL
    @State private var path: [Route] = RootView.startPath(StartRoute.parse(ProcessInfo.processInfo.arguments))

    /// The route stack once a picker ended: its screen goes, whatever else
    /// is on top (a screen the user already left leaves the stack alone).
    static func removingPick(_ path: [Route]) -> [Route] {
        if case .pick = path.last { return Array(path.dropLast()) }
        return path
    }

    /// Where a core `TapAction` takes the stack (pure but for taking the conversation's model). `None` does nothing. A conversation replaces the session's conversation
    /// on top, so stacking links never grows the stack; it is titled by the
    /// sidebar's label, else its id.
    /// An action of a workspace that is not shown switches to it when `entry`
    /// (the core's saved-workspace lookup) knows it.
    static func follow(
        _ action: TapAction, shown: [SessionModel], path: [Route],
        entry: (String) -> WorkspaceEntry? = { _ in nil }
    ) -> TapStep {
        func switching(_ workspace: String) -> TapStep {
            guard let saved = entry(workspace) else { return .none }
            return .switchTo(saved, action)
        }
        switch action {
        case .openUrl(let url):
            guard let url = URL(string: url) else { return .none }
            return .openURL(url)
        case .openConversation(let workspace, let id, let message):
            guard let session = shown.first(where: { $0.key == workspace }) else { return switching(workspace) }
            guard let conversation = session.conversation(id: id, title: session.label(of: id) ?? id) else {
                return .none
            }
            let kept = removingConversations(of: session, from: path)
            let route = Route.conversation(session, conversation)
            let next = kept.contains(.session(session)) ? kept + [route] : [.session(session), route]
            return .show(session, conversation, path: next, jump: message)
        case .openThread(let workspace, let id, let root, let reply):
            guard let session = shown.first(where: { $0.key == workspace }) else { return switching(workspace) }
            if case .thread(let owner, let open)? = path.last, owner === session,
                open.shows(conversation: id, root: root),
                case .conversation(_, let conversation)? = path.dropLast().last
            {
                return .showThread(session, conversation, open, path: path, jump: reply)
            }
            guard let conversation = session.conversation(id: id, title: session.label(of: id) ?? id),
                let thread = session.thread(conversation: id, root: root, reply: reply)
            else { return .none }
            let kept = removingConversations(of: session, from: path, keeping: conversation)
            let base = kept.contains(.session(session)) ? kept : [.session(session)]
            let route = Route.conversation(session, conversation)
            let next = (base.contains(route) ? base : base + [route]) + [.thread(session, thread)]
            return .showThread(session, conversation, thread, path: next, jump: nil)
        case .showPerson(let workspace, let user):
            guard let session = shown.first(where: { $0.key == workspace }) else { return switching(workspace) }
            if case .profile(let owner, let open)? = path.last, owner === session, open.user == user {
                return .showProfile(session, open, path: path)
            }
            guard let model = session.profile(user: user) else { return .none }
            // A profile on top is replaced, so stacking people never grows the stack.
            var base = path
            if case .profile(let owner, _)? = base.last, owner === session { base.removeLast() }
            let next = base.contains(.session(session)) ? base : [.session(session)]
            return .showProfile(session, model, path: next + [.profile(session, model)])
        case .none:
            return .none
        }
    }

    /// Carries out a step: the address goes to the system; a conversation selects
    /// its row, is told how to pop itself, takes the new stack and jumps to its
    /// message. Returns the stack. The replaced conversation is closed by the
    /// stack's change, after the new model took the session's focus, so it does
    /// not blur.
    static func perform(
        _ step: TapStep, path: [Route], openURL: (URL) -> Void, dismiss: @escaping (SessionModel) -> Void
    ) -> [Route] {
        switch step {
        case .openURL(let url):
            openURL(url)
            return path
        case .show(let owner, let conversation, let next, let jump):
            owner.select(id: conversation.id)
            owner.dismissConversation = { [owner] in dismiss(owner) }
            if let jump { conversation.jump(to: jump) }
            return next
        case .showThread(let owner, let conversation, let thread, let next, let jump):
            owner.select(id: conversation.id)
            owner.dismissConversation = { [owner] in dismiss(owner) }
            if let jump { thread.jump(to: jump) }
            return next
        case .showProfile(let owner, _, let next):
            // A session failure pops the profile with the rest of its stack.
            owner.dismissConversation = { [owner] in dismiss(owner) }
            return next
        case .switchTo, .none:
            return path
        }
    }

    /// Whether the replay of a tap still applies once the switched-to session
    /// opened: no newer tap came (`generation` is the tap's, `current` the
    /// latest), the stack still starts with that session, and the workspace is
    /// signed in (an expired one stays on its sign-in-again state).
    static func shouldReplay(
        generation: Int, current: Int, path: [Route], session: SessionModel, entry: WorkspaceEntry
    ) -> Bool {
        guard generation == current, entry.status == .ready else { return false }
        if case .session(let first)? = path.first { return first === session }
        return false
    }

    /// A tap in a message of `session`: the core says what it does.
    private func tapped(_ target: RunTarget, in session: SessionModel) {
        guard let sessions else { return }
        apply(sessions.tap(key: session.key, target: target))
    }

    /// A tap on a thread summary of `conversation`: the same step as a link to it.
    private func openThread(_ root: String, of conversation: ConversationModel, in session: SessionModel) {
        guard !path.isEmpty else { return }
        apply(.openThread(workspace: session.key, conversation: conversation.id, root: root, reply: nil))
    }

    /// A conversation a profile's "Message" opens: the same step as a link to it.
    private func openConversation(_ id: String, in session: SessionModel) {
        guard !path.isEmpty else { return }
        apply(.openConversation(workspace: session.key, conversation: id, message: nil))
    }

    /// Carries out what the core said. An action of another signed-in workspace
    /// switches to it and replays once it is open; a newer tap drops that replay.
    private func apply(_ action: TapAction) {
        tapGeneration += 1
        let generation = tapGeneration
        let step = RootView.follow(action, shown: shown, path: path, entry: { sessions?.entry(key: $0) })
        guard case .switchTo(let entry, let replay) = step, let sessions else {
            path = RootView.perform(step, path: path, openURL: { openURL($0) }) { owner in
                path = RootView.removingConversations(of: owner, from: path)
            }
            return
        }
        let model = sessions.model(for: entry)
        path = [.session(model)]
        Task { @MainActor in
            await model.opened()
            guard
                RootView.shouldReplay(
                    generation: generation, current: tapGeneration, path: path, session: model, entry: entry)
            else { return }
            let next = RootView.follow(replay, shown: RootView.sessions(in: path), path: path)
            path = RootView.perform(next, path: path, openURL: { openURL($0) }) { owner in
                path = RootView.removingConversations(of: owner, from: path)
            }
        }
    }

    private static func startPath(_ start: StartRoute?) -> [Route] {
        switch start {
        case .service: [.service]
        case .signIn(let id): [.service, .signIn(id)]
        case .picker, .sidebar, .channel, .thread, .profile, .appearance: []  // set once the core is up, see `start()`
        case nil: []
        }
    }

    var body: some View {
        ZStack {
            Color("BrandBackground").ignoresSafeArea()
            if showingSplash {
                SplashView()
                    .transition(.opacity)
            } else if let core {
                flow(core)
                    .transition(.opacity)
            } else {
                LaunchFailureView(message: failure ?? "")
                    .transition(.opacity)
            }
        }
        .task { await start() }
        .onChange(of: path) { path in
            let live = RootView.sessions(in: path)
            let open = RootView.conversations(in: path)
            let threads = RootView.threads(in: path)
            let profiles = RootView.profiles(in: path)
            RootView.switchProfiles(from: openProfiles, to: path)
            for (session, thread) in RootView.removedThreads(openThreads, from: path) {
                session.close(thread)
            }
            for (session, conversation) in RootView.removedConversations(openConversations, from: path) {
                session.close(conversation)
            }
            for model in RootView.removed(shown, from: path) { model.leave() }
            shown = live
            openConversations = open
            openThreads = threads
            openProfiles = profiles
        }
        .onChange(of: scenePhase) { phase in
            for model in shown {
                if phase == .background {
                    model.pause()
                } else if phase == .active {
                    model.resume()
                }
            }
        }
    }

    /// The sessions on a route stack.
    static func sessions(in path: [Route]) -> [SessionModel] {
        path.compactMap { if case .session(let model) = $0 { model } else { nil } }
    }

    /// The sessions of `shown` that `path` no longer holds: they end.
    static func removed(_ shown: [SessionModel], from path: [Route]) -> [SessionModel] {
        let live = sessions(in: path)
        return shown.filter { model in !live.contains(model) }
    }

    typealias OpenConversation = (session: SessionModel, conversation: ConversationModel)

    /// The conversations on a route stack, with their sessions.
    static func conversations(in path: [Route]) -> [OpenConversation] {
        path.compactMap {
            if case .conversation(let session, let conversation) = $0 { (session, conversation) } else { nil }
        }
    }

    /// The conversations of `shown` that `path` no longer holds: they close.
    static func removedConversations(_ shown: [OpenConversation], from path: [Route]) -> [OpenConversation] {
        let live = conversations(in: path)
        return shown.filter { entry in !live.contains { $0.conversation === entry.conversation } }
    }

    /// The stack without the conversations and threads of `session`, except the
    /// conversation `keeping` (the one already on the stack that a link shows).
    static func removingConversations(
        of session: SessionModel, from path: [Route], keeping: ConversationModel? = nil
    ) -> [Route] {
        path.filter { route in
            switch route {
            case .conversation(let owner, let model): owner !== session || model === keeping
            case .thread(let owner, _): owner !== session
            case .profile(let owner, _): owner !== session
            default: true
            }
        }
    }

    typealias OpenThread = (session: SessionModel, thread: ThreadModel)

    /// The threads on a route stack, with their sessions.
    static func threads(in path: [Route]) -> [OpenThread] {
        path.compactMap { if case .thread(let session, let thread) = $0 { (session, thread) } else { nil } }
    }

    /// The threads of `shown` that `path` no longer holds: they close.
    static func removedThreads(_ shown: [OpenThread], from path: [Route]) -> [OpenThread] {
        let live = threads(in: path)
        return shown.filter { entry in !live.contains { $0.thread === entry.thread } }
    }

    typealias OpenProfile = (session: SessionModel, profile: ProfileModel)

    /// The profiles on a route stack, with their sessions.
    static func profiles(in path: [Route]) -> [OpenProfile] {
        path.compactMap { if case .profile(let session, let profile) = $0 { (session, profile) } else { nil } }
    }

    /// The stack changed: a profile it gained opens before the ones it lost
    /// close, so the core never sits with no open profile in between.
    static func switchProfiles(from shown: [OpenProfile], to path: [Route]) {
        for (_, profile) in profiles(in: path) { profile.start() }
        for (session, profile) in removedProfiles(shown, from: path) { session.close(profile) }
    }

    /// The profiles of `shown` that `path` no longer holds: they close.
    static func removedProfiles(_ shown: [OpenProfile], from path: [Route]) -> [OpenProfile] {
        let live = profiles(in: path)
        return shown.filter { entry in !live.contains { $0.profile === entry.profile } }
    }

    /// A tapped sidebar row: its conversation goes on the stack (once).
    private func open(_ row: SidebarRowView, in session: SessionModel) {
        guard let conversation = session.conversation(for: row) else { return }
        session.dismissConversation = { [session] in
            path = RootView.removingConversations(of: session, from: path)
        }
        if case .conversation(_, let last)? = path.last, last === conversation { return }
        path.append(.conversation(session, conversation))
    }

    private func flow(_ core: ParlaCore) -> some View {
        let strings = Strings(core: core)
        let sections = sections ?? SignInSections(available: [], planned: [], defaultId: nil)
        return NavigationStack(path: $path) {
            WelcomeView(strings: strings, features: core.welcomeFeatures(platform: .ios)) { path.append(.service) }
                .toolbar(.hidden, for: .navigationBar)
                .toolbarBackground(.hidden, for: .navigationBar)
                .navigationDestination(for: Route.self) { route in
                    switch route {
                    case .service:
                        ServiceView(
                            strings: strings,
                            selection: ServiceSelection(sections: sections),
                            onContinue: { path.append(.signIn($0.id)) }
                        )
                    case .signIn(let id):
                        let environment = signIn
                        let interrupted = strings("signin-error-interrupted")
                        SignInView(
                            strings: strings,
                            providerName: sections.available.first { $0.id == id }?.name ?? id,
                            model: SignInModel(
                                providerId: id,
                                service: {
                                    BridgeSignIn(
                                        service: try environment.service(core: core), interrupted: interrupted)
                                },
                                browser: environment.host,
                                startFailure: interrupted,
                                onDone: { added in
                                    Task {
                                        // The workspace the user just added, not the first one saved.
                                        if let session = await openAdded(added.map(\.key)) {
                                            path = [session]
                                        } else {
                                            path.append(.signedIn(added.map(\.name)))
                                        }
                                    }
                                },
                                onPick: { path.append(.pick($0)) },
                                onPickEnded: { path = RootView.removingPick(path) },
                                makeWeb: { environment.makeWebBridge() }),
                            applyLocale: { core.followSystemLanguage() }
                        )
                    case .pick(let picker):
                        WorkspacePickerView(
                            strings: strings, model: picker,
                            applyLocale: { core.followSystemLanguage() })
                    case .session(let model):
                        SidebarScreen(
                            strings: strings, model: model, signInAgain: { path = [.service] },
                            onOpen: { open($0, in: model) }, appearance: appearance,
                            startsOnAppearance: StartRoute.parse(ProcessInfo.processInfo.arguments) == .appearance)
                    case .conversation(let session, let conversation):
                        ConversationScreen(
                            strings: strings, model: conversation,
                            onTap: { tapped($0, in: session) },
                            onThread: { openThread($0, of: conversation, in: session) })
                    case .thread(let session, let thread):
                        ThreadScreen(
                            strings: strings, model: thread,
                            onTap: { tapped($0, in: session) })
                    case .profile(let session, let profile):
                        ProfileScreen(
                            strings: strings, model: profile,
                            onTap: { tapped($0, in: session) },
                            onOpenConversation: { openConversation($0, in: session) })
                    case .signedIn(let names):
                        SignInResultView(strings: strings, names: names)
                    }
                }
        }
    }

    /// Opens the workspace used last (the core's rule).
    private func openAtLaunch() async -> Route? {
        guard let sessions, let entry = await sessions.atLaunch() else { return nil }
        return .session(sessions.model(for: entry))
    }

    /// Opens the workspace a sign-in just added.
    private func openAdded(_ keys: [String]) async -> Route? {
        guard let sessions, let entry = await sessions.added(keys) else { return nil }
        return .session(sessions.model(for: entry))
    }

    private func start() async {
        let launched = ContinuousClock.now
        let result = await Task.detached(priority: .userInitiated) { () -> Result<(ParlaCore, SignInSections, WorkspacesProtocol?), Error> in
            Result {
                let support = FileManager.default.urls(
                    for: .applicationSupportDirectory,
                    in: .userDomainMask
                )[0]
                let core = try ParlaCore(
                    dataDir: support.appendingPathComponent("Parla", isDirectory: true).path
                )
                core.followSystemLanguage()
                // Saved workspaces are optional: without them the user can still sign in.
                return (core, core.signInSections(), try? core.workspaces(keychain: KeychainStore()))
            }
        }.value
        switch result {
        case .success(let (opened, loaded, workspaces)):
            sections = loaded
            appearance = AppearanceModel(port: CoreThemes(core: opened))
            core = opened
            sessions = workspaces.map { SessionEnvironment(workspaces: $0) }
            // A route the user already took while this loaded stays.
            if StartRoute.parse(ProcessInfo.processInfo.arguments) == nil, path.isEmpty,
                let route = await openAtLaunch(), path.isEmpty
            {
                path = [route]
            }
            #if DEBUG
                if StartRoute.parse(ProcessInfo.processInfo.arguments) == .picker {
                    path = [.pick(PickerFixture.model(strings: Strings(core: opened)))]
                }
                let route = StartRoute.parse(ProcessInfo.processInfo.arguments)
                if route == .sidebar || route == .appearance {
                    if let (demo, entry) = try? SidebarFixture.environment(core: opened) {
                        sessions = demo
                        path = [.session(demo.model(for: entry))]
                    }
                }
                if StartRoute.parse(ProcessInfo.processInfo.arguments) == .thread {
                    if let (demo, entry) = try? SidebarFixture.environment(core: opened) {
                        sessions = demo
                        let session = demo.model(for: entry)
                        await session.opened()
                        let id = StartRoute.defaultChannel
                        if let conversation = session.conversation(id: id, title: id) {
                            // The fixture's "Kicking off the roadmap thread" (C1's 50th message).
                            let root = "1741687500.000100"
                            if let thread = session.thread(conversation: id, root: root, reply: nil) {
                                path = [.session(session), .conversation(session, conversation), .thread(session, thread)]
                            }
                        }
                    }
                }
                if StartRoute.parse(ProcessInfo.processInfo.arguments) == .profile {
                    if let (demo, entry) = try? SidebarFixture.environment(core: opened) {
                        sessions = demo
                        let session = demo.model(for: entry)
                        await session.opened()
                        if let profile = session.profile(user: StartRoute.defaultPerson) {
                            session.dismissConversation = { [session] in
                                path = RootView.removingConversations(of: session, from: path)
                            }
                            path = [.session(session), .profile(session, profile)]
                        }
                    }
                }
                if case .channel(let id)? = StartRoute.parse(ProcessInfo.processInfo.arguments) {
                    if let (demo, entry) = try? SidebarFixture.environment(core: opened) {
                        sessions = demo
                        let session = demo.model(for: entry)
                        await session.opened()
                        if let conversation = session.conversation(id: id, title: id) {
                            path = [.session(session), .conversation(session, conversation)]
                        }
                    }
                }
            #endif
        case .failure(let error): failure = "\(error)"
        }
        let minimum = Duration.milliseconds(2200)
        let elapsed = ContinuousClock.now - launched
        if elapsed < minimum {
            try? await Task.sleep(for: minimum - elapsed)
        }
        withAnimation(.easeOut(duration: 0.3)) {
            showingSplash = false
        }
    }
}

/// Shown only when the Rust core cannot open its data directory.
struct LaunchFailureView: View {
    let message: String

    var body: some View {
        Text(message)
            .parlaFont(ParlaTokens.fontSizeMd)
            .foregroundStyle(ParlaTokens.textMuted)
            .multilineTextAlignment(.center)
            .padding(ParlaTokens.space8)
    }
}

/// Keeps the interactive back swipe working when a stack's root hides its bar.
extension UINavigationController: @retroactive UIGestureRecognizerDelegate {
    override open func viewDidLoad() {
        super.viewDidLoad()
        interactivePopGestureRecognizer?.delegate = self
    }

    public func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        viewControllers.count > 1
    }
}
