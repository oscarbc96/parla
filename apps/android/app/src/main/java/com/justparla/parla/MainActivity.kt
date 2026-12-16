package com.justparla.parla

import android.app.Application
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
import com.justparla.parla.core.MobilePlatform
import com.justparla.parla.core.ParlaCore
import com.justparla.parla.core.SignInSections
import com.justparla.parla.core.SignInService
import com.justparla.parla.signin.AesGcmCipher
import com.justparla.parla.signin.CustomTabHost
import com.justparla.parla.signin.KeystoreKeychain
import com.justparla.parla.signin.ServicePort
import com.justparla.parla.signin.WebSignInHost
import com.justparla.parla.signin.SignInController
import com.justparla.parla.signin.SignInScreen
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import com.justparla.parla.core.WelcomeFeature
import com.justparla.parla.theme.ParlaTokens
import java.util.Locale
import com.justparla.parla.theme.ParlaTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val model = ViewModelProvider(this, ViewModelProvider.AndroidViewModelFactory.getInstance(application))[AppModel::class.java]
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

    private var loaded = false
    private var webSupported = false
    private var controller: SignInController? = null
    private var controllerProvider: String? = null
    private val main = Handler(Looper.getMainLooper())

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
            start = StartData(
                Strings(core),
                core.welcomeFeatures(MobilePlatform.ANDROID),
                core.signInSections(),
                core.signIn(
                    CustomTabHost(context) { main.post(it) },
                    KeystoreKeychain(context.filesDir.resolve("keychain"), AesGcmCipher.androidKeystore()),
                    webSupported,
                ),
                Executors.newSingleThreadExecutor { Thread(it, "parla-signin").apply { isDaemon = true } },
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
        )
        controller = created
        controllerProvider = providerId
        created.start()
        return created
    }

    /** The user left sign-in: drop the session and what was typed. */
    fun leaveSignIn() {
        controller?.cancel()
        controller?.dispose()
        controller = null
        controllerProvider = null
    }

    override fun onCleared() {
        controller?.dispose()
        controller = null
        start?.let {
            // The queued cancel from dispose runs before the thread stops; then the bridge closes.
            it.signInThread.execute { it.signIn.close() }
            it.signInThread.shutdown()
        }
    }
}

private enum class Screen { WELCOME, SERVICE, SIGN_IN }

@Composable
private fun ParlaApp(model: AppModel) {
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) { model.load() }
        val elapsed = SystemClock.elapsedRealtime() - model.began
        if (elapsed < SPLASH_MILLIS) delay(SPLASH_MILLIS - elapsed)
        model.splashDone = true
    }
    val showSplash = !model.splashDone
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
    var screen by rememberSaveable { mutableStateOf(Screen.WELCOME) }
    var selectedId by rememberSaveable { mutableStateOf(data.sections.defaultId) }
    val selection = ServiceSelection(data.sections, selectedId)
    when (screen) {
        Screen.WELCOME -> WelcomeScreen(data.strings, data.features) { screen = Screen.SERVICE }
        Screen.SERVICE -> {
            BackHandler { screen = Screen.WELCOME }
            ServiceScreen(
                strings = data.strings,
                selection = selection,
                onSelect = { selectedId = selection.select(it).selectedId },
                onBack = { screen = Screen.WELCOME },
                onContinue = { screen = Screen.SIGN_IN },
            )
        }
        Screen.SIGN_IN -> {
            val provider = selection.selected
            if (provider == null) {
                LaunchedEffect(Unit) { screen = Screen.SERVICE }
            } else {
                SignInRoute(data, model, provider.id, provider.name, onBack = { screen = Screen.SERVICE })
            }
        }
    }
}

@Composable
private fun SignInRoute(data: StartData, model: AppModel, providerId: String, providerName: String, onBack: () -> Unit) {
    val context = LocalContext.current
    val controller = remember(providerId) { model.signInController(providerId) }
    val leave = {
        model.leaveSignIn()
        onBack()
    }
    BackHandler(onBack = leave)
    SignInScreen(
        strings = data.strings,
        providerName = providerName,
        state = controller.state,
        controller = controller,
        onOpenUrl = { url -> CustomTabHost(context) { it.run() }.openUrl(url) },
        onBack = leave,
    )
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
