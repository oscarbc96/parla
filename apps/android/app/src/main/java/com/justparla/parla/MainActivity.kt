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
import androidx.compose.runtime.Composable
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
import com.justparla.parla.core.ParlaCore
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

@Composable
private fun ParlaApp(dataDir: String) {
    var showSplash by remember { mutableStateOf(true) }
    var status by remember { mutableStateOf("Starting Parla…") }

    LaunchedEffect(dataDir) {
        val started = SystemClock.elapsedRealtime()
        status = withContext(Dispatchers.IO) {
            try {
                val core = ParlaCore(dataDir)
                val info = core.info()
                "${info.name} ${info.version} · ${core.ping()}"
            } catch (error: Exception) {
                "Parla core failed: ${error.message}"
            }
        }
        val elapsed = SystemClock.elapsedRealtime() - started
        if (elapsed < SPLASH_MILLIS) delay(SPLASH_MILLIS - elapsed)
        showSplash = false
    }

    Surface(
        modifier = Modifier.fillMaxSize(),
        color = MaterialTheme.colorScheme.background,
    ) {
        if (showSplash) {
            SplashScreen()
        } else {
            LaunchView(status)
        }
    }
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

/// Placeholder for the first native screen. It proves the Rust core is linked
/// and callable from Kotlin/Compose; replace the body with the real views.
@Composable
private fun LaunchView(status: String) {
    Text(
        modifier = Modifier
            .safeDrawingPadding()
            .padding(24.dp),
        text = status,
    )
}
