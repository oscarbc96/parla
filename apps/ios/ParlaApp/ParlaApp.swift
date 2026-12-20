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
    case signedIn([String])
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
    @State private var sections: SignInSections?
    @State private var failure: String?
    @State private var signIn = SignInEnvironment()
    @State private var sessions: SessionEnvironment?
    /// The sessions on the route stack, to end the ones that left it.
    @State private var shown: [SessionModel] = []
    /// The conversations on the route stack, to blur the ones that left it.
    @State private var openConversations: [OpenConversation] = []
    @Environment(\.scenePhase) private var scenePhase
    @State private var path: [Route] = RootView.startPath(StartRoute.parse(ProcessInfo.processInfo.arguments))

    /// The route stack once a picker ended: its screen goes, whatever else
    /// is on top (a screen the user already left leaves the stack alone).
    static func removingPick(_ path: [Route]) -> [Route] {
        if case .pick = path.last { return Array(path.dropLast()) }
        return path
    }

    private static func startPath(_ start: StartRoute?) -> [Route] {
        switch start {
        case .service: [.service]
        case .signIn(let id): [.service, .signIn(id)]
        case .picker, .sidebar, .channel: []  // set once the core is up, see `start()`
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
            for (session, conversation) in RootView.removedConversations(openConversations, from: path) {
                session.close(conversation)
            }
            for model in RootView.removed(shown, from: path) { model.leave() }
            shown = live
            openConversations = open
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

    /// The stack without the conversations of `session`.
    static func removingConversations(of session: SessionModel, from path: [Route]) -> [Route] {
        path.filter { route in
            if case .conversation(let owner, _) = route { owner !== session } else { true }
        }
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
                            onOpen: { open($0, in: model) })
                    case .conversation(_, let conversation):
                        ConversationScreen(strings: strings, model: conversation)
                    case .signedIn(let names):
                        SignInResultView(strings: strings, names: names)
                    }
                }
        }
    }

    /// Opens the first saved workspace that is still signed in.
    private func openFirstReady() async -> Route? {
        guard let sessions, let entry = await sessions.firstReady() else { return nil }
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
            core = opened
            sessions = workspaces.map { SessionEnvironment(workspaces: $0) }
            // A route the user already took while this loaded stays.
            if StartRoute.parse(ProcessInfo.processInfo.arguments) == nil, path.isEmpty,
                let route = await openFirstReady(), path.isEmpty
            {
                path = [route]
            }
            #if DEBUG
                if StartRoute.parse(ProcessInfo.processInfo.arguments) == .picker {
                    path = [.pick(PickerFixture.model(strings: Strings(core: opened)))]
                }
                if StartRoute.parse(ProcessInfo.processInfo.arguments) == .sidebar {
                    if let (demo, entry) = try? SidebarFixture.environment(core: opened) {
                        sessions = demo
                        path = [.session(demo.model(for: entry))]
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
