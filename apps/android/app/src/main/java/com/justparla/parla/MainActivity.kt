package com.justparla.parla

import android.os.Bundle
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
import com.justparla.parla.core.SignInOption
import com.justparla.parla.core.SignInSections
import com.justparla.parla.core.WelcomeFeature
import com.justparla.parla.theme.ParlaThemeTokens
import com.justparla.parla.theme.ParlaTokens
import java.util.Locale
import com.justparla.parla.theme.ParlaTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val dataDir = filesDir.resolve("parla").apply { mkdirs() }.absolutePath
        setContent {
            ParlaTheme {
                ParlaApp(dataDir)
            }
        }
    }
}

/** What the first screens show, read from the core once at start. */
private class StartData(
    val strings: Strings,
    val features: List<WelcomeFeature>,
    val sections: SignInSections,
)

private enum class Screen { WELCOME, SERVICE, SIGN_IN }

@Composable
private fun ParlaApp(dataDir: String) {
    var showSplash by remember { mutableStateOf(true) }
    var start by remember { mutableStateOf<StartData?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(dataDir) {
        val started = SystemClock.elapsedRealtime()
        withContext(Dispatchers.IO) {
            try {
                val core = ParlaCore(dataDir)
                core.setLocale(Locale.getDefault().toLanguageTag())
                start = StartData(
                    Strings(core),
                    core.welcomeFeatures(MobilePlatform.ANDROID),
                    core.signInSections(),
                )
            } catch (error: Exception) {
                failure = "Parla core failed: ${error.message}"
            }
        }
        val elapsed = SystemClock.elapsedRealtime() - started
        if (elapsed < SPLASH_MILLIS) delay(SPLASH_MILLIS - elapsed)
        showSplash = false
    }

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
                FirstScreens(data)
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
private fun FirstScreens(data: StartData) {
    var screen by rememberSaveable { mutableStateOf(Screen.WELCOME) }
    var selectedId by rememberSaveable { mutableStateOf(data.sections.defaultId) }
    val selection = ServiceSelection(
        available = data.sections.available.map { it.toCard() },
        planned = data.sections.planned.map { it.toCard() },
        selectedId = selectedId,
    )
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
            BackHandler { screen = Screen.SERVICE }
            SignInPlaceholder(
                data.strings("mobile-signin-placeholder", mapOf("name" to selection.selected?.name.orEmpty())),
            )
        }
    }
}

private fun SignInOption.toCard() =
    ServiceCard(id, name, initials, description, available, capabilities)

/** Stands in until the sign-in screen lands. */
@Composable
private fun SignInPlaceholder(text: String) {
    Text(
        modifier = Modifier
            .fillMaxSize()
            .background(ParlaThemeTokens.colors.bgApp)
            .safeDrawingPadding()
            .padding(ParlaTokens.space8),
        text = text,
        color = ParlaThemeTokens.colors.textDefault,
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
