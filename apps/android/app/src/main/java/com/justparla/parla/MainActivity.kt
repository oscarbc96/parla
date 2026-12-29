package com.justparla.parla

import android.app.Activity
import android.app.Application
import android.content.Context
import android.content.ContextWrapper
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.LocalOverscrollFactory
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.compose.ui.platform.LocalContext
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.airbnb.lottie.compose.LottieAnimation
import com.airbnb.lottie.compose.LottieClipSpec
import com.airbnb.lottie.compose.LottieCompositionSpec
import com.airbnb.lottie.compose.rememberLottieComposition
import com.justparla.parla.core.CandidateView
import com.justparla.parla.core.FirstSyncList
import com.justparla.parla.core.FirstSyncListView
import com.justparla.parla.core.Session
import com.justparla.parla.core.WorkspaceEntry
import com.justparla.parla.core.MobilePlatform
import com.justparla.parla.core.Workspaces
import com.justparla.parla.core.ParlaCore
import com.justparla.parla.core.SignInSections
import com.justparla.parla.core.SignInService
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.runtime.DisposableEffect
import com.justparla.parla.firstsync.FirstSyncController
import com.justparla.parla.firstsync.FirstSyncScreen
import com.justparla.parla.core.FirstSyncPhase
import com.justparla.parla.home.HomeCoordinator
import com.justparla.parla.home.HomeScreen
import com.justparla.parla.home.Launch
import com.justparla.parla.home.opensHome
import com.justparla.parla.home.Scheduler
import com.justparla.parla.home.WorkspacesHomePort
import com.justparla.parla.home.WorkspacesScreen
import com.justparla.parla.firstsync.OnceOrFail
import com.justparla.parla.firstsync.WorkspacesPort
import com.justparla.parla.signin.AesGcmCipher
import com.justparla.parla.signin.CustomTabHost
import com.justparla.parla.signin.KeystoreKeychain
import com.justparla.parla.signin.ServicePort
import com.justparla.parla.signin.WebSignInHost
import com.justparla.parla.signin.SignInController
import com.justparla.parla.signin.SignInScreen
import java.util.concurrent.ExecutorService
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.Executors
import com.justparla.parla.core.WelcomeFeature
import com.justparla.parla.theme.ParlaTokens
import java.util.Locale
import com.justparla.parla.theme.AppearanceModel
import com.justparla.parla.theme.CoreThemes
import com.justparla.parla.theme.ParlaTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val model = ViewModelProvider(this, ViewModelProvider.AndroidViewModelFactory.getInstance(application))[AppModel::class.java]
        model.startRoute = startRoute(intent)
        setContent {
            ParlaTheme {
                ParlaApp(model)
            }
        }
    }
}

/** What the first screens show, read from the core once at start. */
internal class StartData(
    val strings: Strings,
    val features: List<WelcomeFeature>,
    val sections: SignInSections,
    /** One per app: it owns the sign-in bridge thread. */
    val signIn: SignInService,
    val signInThread: ExecutorService,
    /** The themes on offer; making it applies the picked ones. */
    val appearance: AppearanceModel,
)

/**
 * Outlives configuration changes: the core, and the sign-in controller with
 * what the user typed (kept in memory only; secrets never enter a saved Bundle).
 */
internal class AppModel(app: Application) : AndroidViewModel(app) {
    var start by mutableStateOf<StartData?>(null)
        private set
    var failure by mutableStateOf<String?>(null)
        private set
    var splashDone by mutableStateOf(false)
    val began: Long = SystemClock.elapsedRealtime()

    /** The screenshot route of a debug build; set before [load], applied once. */
    var startRoute: StartRoute? = null
    var startRouteApplied = false

    private var loaded = false
    private var webSupported = false
    private var core: ParlaCore? = null
    private var keychain: KeystoreKeychain? = null
    private var firstSync: FirstSyncController? = null
    private val syncThread: ExecutorService by lazy {
        Executors.newSingleThreadExecutor { Thread(it, "parla-first-sync").apply { isDaemon = true } }
    }

    /** Opened on first use, on [syncThread]: it starts the session bridge thread. A failure is final. */
    private val workspacesOnce = OnceOrFail {
        if (startRoute?.demo == true) demoWorkspaces(checkNotNull(core)) else checkNotNull(core).workspaces(checkNotNull(keychain))
    }

    /** The workspaces to set up and the ones done, as the core's list; made on [syncThread]. */
    @Volatile
    private var list: FirstSyncList? = null

    /** The list as it stands; here so a rotation keeps it. */
    var listView by mutableStateOf<FirstSyncListView?>(null)
        private set
    private var controller: SignInController? = null
    private var controllerProvider: String? = null
    private val main = Handler(Looper.getMainLooper())

    /** Bumped by every "sign in again" from Home and by [dropQueue]: a queued task of an older one does nothing. */
    @Volatile
    private var signInToken = 0

    /** Runs [block] on [syncThread]; once it is shut down (the ViewModel is gone) the work is dropped. */
    private fun submit(block: () -> Unit) {
        try {
            syncThread.execute(block)
        } catch (_: RejectedExecutionException) {
        }
    }

    /** False while the app is stopped; the coordinator starts a controller made then paused. */
    private var foreground = true

    /** The activity went to the background or came back (not for a rotation). */
    fun setForeground(value: Boolean) {
        foreground = value
        if (start != null) home.foreground = value
    }

    /** Where the app opens, once the saved workspaces are read; null until then. */
    var route by mutableStateOf<Launch?>(null)
        private set

    /** Home's one open session; its request and sidebar survive a rotation here. */
    val home: HomeCoordinator by lazy {
        val strings = checkNotNull(start).strings
        HomeCoordinator(
            WorkspacesHomePort({ workspacesOnce.get() }, { strings("signin-error-interrupted") }),
            { main.post(it) },
            syncThread,
            object : Scheduler {
                override fun schedule(delayMillis: Long, task: Runnable): () -> Unit {
                    main.postDelayed(task, delayMillis)
                    return { main.removeCallbacks(task) }
                }
            },
            System::currentTimeMillis,
        ).also { it.foreground = foreground }
    }

    /** Reads the saved workspaces and opens Home on one, or lands on Welcome ([onEmpty] when none are saved). */
    fun resolveRoute(preferred: String? = null, onEmpty: () -> Unit = {}) {
        home.launch(preferred) {
            route = it
            if (it is Launch.Welcome) onEmpty()
        }
    }

    /** The first sync is over: Home (already showing, loading) opens on the workspaces now saved. */
    fun enterHome(preferred: String?, onEmpty: () -> Unit) {
        leaveFirstSync()
        resolveRoute(preferred, onEmpty)
    }

    /** An expired workspace signs in again: end Home's session and wait for the sign-in. */
    fun signInAgainFromHome(entry: WorkspaceEntry, onRefused: () -> Unit) {
        home.end()
        val mine = ++signInToken
        submit {
            // Back (dropQueue) ran before this task: nothing waits for it any more.
            if (mine != signInToken) return@submit
            val l = list ?: workspacesOnce.get()?.firstSyncList()?.also { if (mine == signInToken) list = it }
            if (mine != signInToken) return@submit
            // The core adds the row (named as the list names it) and waits for the sign-in.
            val taken = l != null && try { l.signInAgain(entry.key) } catch (_: Throwable) { false }
            if (l != null) publish(l)
            if (!taken) main.post { home.fail(); onRefused() }
        }
    }

    /** Blocking and idempotent: call it off the main thread. */
    @Synchronized
    fun load() {
        if (loaded) return
        loaded = true
        val context = getApplication<Application>()
        try {
            webSupported = WebSignInHost.supported()
            val core = ParlaCore(context.filesDir.resolve("parla").apply { mkdirs() }.absolutePath)
            core.setLocale(Locale.getDefault().toLanguageTag())
            val keychain = KeystoreKeychain(context.filesDir.resolve("keychain"), AesGcmCipher.androidKeystore())
            this.core = core
            this.keychain = keychain
            start = StartData(
                Strings(core),
                core.welcomeFeatures(MobilePlatform.ANDROID),
                core.signInSections(),
                core.signIn(
                    CustomTabHost(context) { main.post(it) },
                    keychain,
                    webSupported,
                ),
                Executors.newSingleThreadExecutor { Thread(it, "parla-signin").apply { isDaemon = true } },
                AppearanceModel(CoreThemes(core)),
            )
        } catch (error: Exception) {
            failure = error.toString()
        }
    }

    /** The live controller for [providerId], opened on first use. */
    fun signInController(providerId: String): SignInController {
        controller?.let { if (controllerProvider == providerId) return it }
        controller?.dispose()
        val data = checkNotNull(start)
        val created = SignInController(
            service = ServicePort(data.signIn),
            providerId = providerId,
            post = { main.post(it) },
            background = data.signInThread,
            webRun = if (webSupported) ({ WebSignInHost(getApplication<Application>()) { main.post(it) } }) else null,
            onRefreshed = { home.refreshed(it) },
        )
        controller = created
        controllerProvider = providerId
        created.start()
        return created
    }

    /** The live first-sync controller for [key]; a different key ends the one before. */
    fun firstSyncController(key: String): FirstSyncController {
        firstSync?.let { if (it.key == key) return it }
        firstSync?.end()
        val strings = checkNotNull(start).strings
        val port = WorkspacesPort({ workspacesOnce.get() }, { strings("signin-error-interrupted") })
        val created = FirstSyncController(
            port, key, { main.post(it) }, syncThread,
            track = { s -> (s as? Session)?.let { list?.track(it) }; refreshList() },
        )
        firstSync = created
        created.start()
        return created
    }

    /** Reads the list again, off the main thread, and shows it. */
    fun refreshList() {
        val l = list ?: return
        syncThread.execute { publish(l) }
    }

    private fun publish(l: FirstSyncList) {
        val v = try { l.view() } catch (_: Throwable) { return }
        main.post { if (list === l) listView = v }
    }

    /** A sign-in finished: the core's list takes it. [done] gets false when it gives nothing to set up. */
    fun signedIn(added: List<CandidateView>, refreshed: List<String>, done: (Boolean) -> Unit) {
        added.firstOrNull { it.ready }?.let { home.added(it.key) }
        syncThread.execute {
            val l = list ?: workspacesOnce.get()?.firstSyncList()?.also { list = it }
            val took = l != null && try { l.add(added, refreshed) } catch (_: Throwable) { false }
            val v = if (took) l?.view() else null
            main.post {
                if (v != null) listView = v
                done(took)
            }
        }
    }

    /** Back on a failed or blocked workspace: end it and move to the next. */
    fun skipFirstSync() {
        val l = list ?: return
        val key = listView?.current ?: return
        endFirstSync()
        syncThread.execute { l.skip(key); publish(l) }
    }

    /** The current workspace's sign-in expired: end it and wait for a new sign-in. */
    fun signInAgain() {
        val l = list ?: return
        val key = listView?.current ?: return
        endFirstSync()
        syncThread.execute { l.awaitSignIn(key); publish(l) }
    }

    /** The user backed out of sign-in: nothing waits for it any more. */
    fun dropQueue() {
        signInToken++
        list = null
        listView = null
    }

    /** The first-sync screen is over: end its session and forget the list. */
    fun leaveFirstSync() {
        endFirstSync()
        dropQueue()
    }

    private fun endFirstSync() {
        firstSync?.end()
        firstSync = null
    }

    /** The user left sign-in: drop the session and what was typed. */
    fun leaveSignIn() {
        controller?.cancel()
        controller?.dispose()
        controller = null
        controllerProvider = null
    }

    override fun onCleared() {
        if (start != null) home.end()
        firstSync?.end()
        firstSync = null
        // The queued end runs before the thread stops; then the bridge closes.
        syncThread.execute { workspacesOnce.created?.close() }
        syncThread.shutdown()
        controller?.dispose()
        controller = null
        start?.let {
            // The queued cancel from dispose runs before the thread stops; then the bridge closes.
            it.signInThread.execute { it.signIn.close() }
            it.signInThread.shutdown()
        }
    }
}

@Composable
private fun ParlaApp(model: AppModel) {
    // Whether the app is in the foreground, for a Home that opens while it is stopped.
    val owner = LocalLifecycleOwner.current
    val activity = LocalContext.current.findActivity()
    DisposableEffect(owner) {
        model.setForeground(owner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED))
        val observer = LifecycleEventObserver { _, event ->
            // A rotation recreates the activity; the app stays in the foreground.
            if (activity?.isChangingConfigurations != true) when (event) {
                Lifecycle.Event.ON_START -> model.setForeground(true)
                Lifecycle.Event.ON_STOP -> model.setForeground(false)
                else -> Unit
            }
        }
        owner.lifecycle.addObserver(observer)
        onDispose { owner.lifecycle.removeObserver(observer) }
    }
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) { model.load() }
        val elapsed = SystemClock.elapsedRealtime() - model.began
        if (elapsed < SPLASH_MILLIS) delay(SPLASH_MILLIS - elapsed)
        model.splashDone = true
    }
    LaunchedEffect(model.start) { if (model.start != null && model.route == null) model.resolveRoute() }
    val showSplash = !model.splashDone || (model.start != null && model.route == null)
    val start = model.start
    val failure = model.failure

    // No bounce or glow: the screens scroll only when their content overflows.
    CompositionLocalProvider(LocalOverscrollFactory provides null) {
        Surface(
            modifier = Modifier.fillMaxSize(),
            color = MaterialTheme.colorScheme.background,
        ) {
            val data = start
            if (showSplash) {
                SplashScreen()
            } else if (data != null) {
                FirstScreens(data, model)
            } else {
                Text(
                    modifier = Modifier
                        .safeDrawingPadding()
                        .padding(ParlaTokens.space8),
                    text = failure.orEmpty(),
                )
            }
        }
    }
}

@Composable
private fun FirstScreens(data: StartData, model: AppModel) {
    var screen by rememberSaveable {
        mutableStateOf(model.startRoute?.screen ?: if (model.route?.opensHome == true) Screen.HOME else Screen.WELCOME)
    }
    var origin by rememberSaveable { mutableStateOf(Origin.START) }
    var selectedId by rememberSaveable {
        mutableStateOf((model.startRoute as? StartRoute.SignIn)?.providerId ?: data.sections.defaultId)
    }
    val selection = ServiceSelection(data.sections, selectedId)
    if (homeSessionShown(screen, origin)) HomeLifecycle(model)
    DemoRoute(model)
    when (screen) {
        Screen.HOME -> HomeRoute(
            data, model,
            onSwitcher = { model.home.reload(); screen = Screen.WORKSPACES },
            onSignInAgain = { entry ->
                selectedId = entry.provider
                origin = Origin.HOME_EXPIRED
                model.signInAgainFromHome(entry) {
                    // The core refused the key: back on Home, which shows its error and Try again.
                    origin = Origin.START
                    screen = Screen.HOME
                }
                screen = Screen.SIGN_IN
            },
            onRetryList = { model.resolveRoute(onEmpty = { screen = Screen.WELCOME }) },
            startsOnAppearance = model.startRoute == StartRoute.Appearance,
        )
        Screen.WORKSPACES -> {
            BackHandler { screen = Screen.HOME }
            WorkspacesScreen(
                strings = data.strings,
                entries = model.home.entries,
                currentKey = model.home.current?.key,
                onBack = { screen = Screen.HOME },
                onChoose = { model.home.switchTo(it.key); screen = Screen.HOME },
                onAdd = { origin = Origin.ADD; screen = Screen.SERVICE },
            )
        }
        Screen.WELCOME -> WelcomeScreen(data.strings, data.features) { screen = Screen.SERVICE }
        Screen.SERVICE -> {
            val back = {
                screen = backFromService(origin)
                if (origin == Origin.ADD) {
                    origin = Origin.START
                    // Ended by a sign-in that brought workspaces: open it again.
                    if (model.home.current == null) model.resolveRoute(onEmpty = { screen = Screen.WELCOME })
                }
            }
            BackHandler(onBack = back)
            ServiceScreen(
                strings = data.strings,
                selection = selection,
                onSelect = { selectedId = selection.select(it).selectedId },
                onBack = back,
                onContinue = { screen = Screen.SIGN_IN },
            )
        }
        Screen.SIGN_IN -> {
            val provider = selection.selected
            if (provider == null) {
                LaunchedEffect(Unit) { screen = Screen.SERVICE }
            } else {
                SignInRoute(
                    data, model, provider.id, provider.name,
                    onBack = {
                        screen = backFromSignIn(origin)
                        if (origin == Origin.HOME_EXPIRED) {
                            // Nothing was signed in: Home opens again on the saved workspaces.
                            origin = Origin.START
                            model.resolveRoute(onEmpty = { screen = Screen.WELCOME })
                        }
                    },
                    onAdded = {
                        if (origin == Origin.HOME_EXPIRED) origin = Origin.START
                        // Home's session ends; it opens again after the first sync.
                        if (origin == Origin.ADD) model.home.end()
                        screen = Screen.FIRST_SYNC
                    },
                )
            }
        }
        Screen.FIRST_SYNC -> {
            val provider = selection.selected
            val listView = model.listView
            if (provider == null || listView == null ||
                (listView.readyNames.isEmpty() && firstSyncOver(listView.finished, listView.currentFailed))
            ) {
                // Every way out ends the session.
                LaunchedEffect(Unit) {
                    model.leaveFirstSync()
                    screen = afterNothingSynced(origin)
                    if (screen == Screen.HOME) {
                        origin = Origin.START
                        model.resolveRoute(onEmpty = { screen = Screen.WELCOME })
                    }
                }
            } else {
                FirstSyncRoute(
                    data, model, provider.name, listView,
                    onHome = { origin = Origin.START; screen = Screen.HOME },
                    onNoWorkspaces = { screen = Screen.WELCOME },
                    onSignInAgain = { screen = Screen.SIGN_IN },
                )
            }
        }
    }
}

/** Opens what a demo screenshot route names, once the demo's sidebar is in. */
@Composable
private fun DemoRoute(model: AppModel) {
    val route = model.startRoute?.takeIf { it.demo } ?: return
    val controller = model.home.controller ?: return
    val sections = controller.state.sidebar?.sections ?: return
    LaunchedEffect(controller) {
        if (model.startRouteApplied) return@LaunchedEffect
        model.startRouteApplied = true
        val title = sections.flatMap { it.rows }.firstOrNull { it.id == DEMO_CHANNEL }?.label ?: DEMO_CHANNEL
        when (route) {
            StartRoute.Channel -> controller.openTimeline(DEMO_CHANNEL, title)
            StartRoute.Thread -> {
                controller.openTimeline(DEMO_CHANNEL, title)
                controller.openThread(DEMO_CHANNEL, DEMO_THREAD_ROOT, null)
            }
            StartRoute.Profile -> controller.openProfile(DEMO_PERSON)
            else -> Unit
        }
    }
}

@Composable
private fun SignInRoute(data: StartData, model: AppModel, providerId: String, providerName: String, onBack: () -> Unit, onAdded: () -> Unit) {
    val context = LocalContext.current
    val controller = remember(providerId) { model.signInController(providerId) }
    val leave = {
        model.leaveSignIn()
        model.dropQueue()
        onBack()
    }
    BackHandler(onBack = leave)
    // The picker added or refreshed workspaces: each one gets its first sync.
    val ready = controller.state.candidates
    val refreshed = controller.state.refreshed
    if (controller.state.phase == com.justparla.parla.signin.Phase.DONE) {
        LaunchedEffect(ready, refreshed) {
            model.signedIn(ready, refreshed) { took ->
                if (took) {
                    model.leaveSignIn()
                    onAdded()
                }
            }
        }
    }
    SignInScreen(
        strings = data.strings,
        providerName = providerName,
        state = controller.state,
        controller = controller,
        onOpenUrl = { url -> CustomTabHost(context) { it.run() }.openUrl(url) },
        onBack = leave,
    )
}

/** The first sync of each queued workspace in turn, then Home. */
@Composable
private fun FirstSyncRoute(
    data: StartData,
    model: AppModel,
    providerName: String,
    list: FirstSyncListView,
    onHome: () -> Unit,
    onNoWorkspaces: () -> Unit,
    onSignInAgain: () -> Unit,
) {
    val openHome = { preferred: String? ->
        onHome()
        model.enterHome(preferred, onNoWorkspaces)
    }
    val current = list.current
    if (current == null || firstSyncOver(list.finished, list.currentFailed)) {
        // Nothing left to set up and at least one is ready: Home opens its own session.
        // Home shows (loading) first; the queue is dropped after, so no other screen flashes.
        LaunchedEffect(Unit) { openHome(null) }
        return
    }
    val controller = remember(current) { model.firstSyncController(current) }
    // Back moves on to the next workspace; with none left the route exits.
    BackHandler(onBack = model::skipFirstSync)
    val owner = LocalLifecycleOwner.current
    val activity = LocalContext.current.findActivity()
    val state = controller.state
    val syncing = state.phase != FirstSyncPhase.READY
    DisposableEffect(owner, controller, syncing) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                // A rotation recreates the activity; the session keeps going.
                Lifecycle.Event.ON_STOP -> if (activity?.isChangingConfigurations != true) controller.pause()
                Lifecycle.Event.ON_START -> if (activity?.isChangingConfigurations != true) controller.resume()
                else -> Unit
            }
        }
        if (syncing) owner.lifecycle.addObserver(observer)
        onDispose { owner.lifecycle.removeObserver(observer) }
    }
    // Progress moves the list's rows and the current workspace.
    LaunchedEffect(state) { model.refreshList() }
    FirstSyncScreen(
        strings = data.strings,
        providerName = providerName,
        state = state,
        list = list,
        onRetry = controller::retry,
        onOpen = { openHome(current) },
        onSignInAgain = {
            model.signInAgain()
            onSignInAgain()
        },
    )
}

/** Home (the session is paused and resumed with the app by [HomeLifecycle]). */
@Composable
private fun HomeRoute(
    data: StartData,
    model: AppModel,
    onSwitcher: () -> Unit,
    onSignInAgain: (WorkspaceEntry) -> Unit,
    onRetryList: () -> Unit,
    startsOnAppearance: Boolean = false,
) {
    val coordinator = model.home
    HomeScreen(data.strings, coordinator, onSwitcher, onSignInAgain, onRetryList, data.appearance, startsOnAppearance)
}

/** The app going to the background pauses Home's session; coming back resumes it. */
@Composable
private fun HomeLifecycle(model: AppModel) {
    val controller = model.home.controller
    val owner = LocalLifecycleOwner.current
    val activity = LocalContext.current.findActivity()
    DisposableEffect(owner, controller) {
        val observer = LifecycleEventObserver { _, event ->
            // A rotation recreates the activity; the session keeps going.
            val rotating = activity?.isChangingConfigurations == true
            when (event) {
                Lifecycle.Event.ON_STOP -> if (!rotating) controller?.pause()
                Lifecycle.Event.ON_START -> if (!rotating) controller?.resume()
                else -> Unit
            }
        }
        // A controller bound while the app is stopped starts paused.
        if (!owner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) controller?.pause()
        owner.lifecycle.addObserver(observer)
        onDispose { owner.lifecycle.removeObserver(observer) }
    }
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

private const val SPLASH_MILLIS = 2_200L

/// The two second brand intro, stopped before the idle loop.
@Composable
private fun SplashScreen() {
    val dark = isSystemInDarkTheme()
    val composition by rememberLottieComposition(
        LottieCompositionSpec.Asset(
            if (dark) "parla-logo-intro-dark.json" else "parla-logo-intro.json",
        ),
    )
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background),
        contentAlignment = Alignment.Center,
    ) {
        LottieAnimation(
            composition = composition,
            clipSpec = LottieClipSpec.Marker("intro"),
            iterations = 1,
            modifier = Modifier
                .size(240.dp)
                .semantics { contentDescription = "Parla" },
        )
    }
}
