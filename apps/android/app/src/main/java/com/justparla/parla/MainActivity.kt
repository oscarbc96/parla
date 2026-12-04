package com.justparla.parla

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.justparla.parla.core.ParlaCore

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val dataDir = filesDir.resolve("parla").apply { mkdirs() }.absolutePath
        setContent {
            MaterialTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    LaunchView(dataDir)
                }
            }
        }
    }
}

/// Placeholder for the first native screen. It proves the Rust core is linked
/// and callable from Kotlin/Jetpack Compose; replace the body with the real views.
@Composable
private fun LaunchView(dataDir: String) {
    val status = remember { mutableStateOf("Starting Parla…") }
    LaunchedEffect(dataDir) {
        status.value = try {
            val core = ParlaCore(dataDir)
            val info = core.info()
            "${info.name} ${info.version} · ${core.ping()}"
        } catch (error: Exception) {
            "Parla core failed: ${error.message}"
        }
    }
    Text(modifier = Modifier.padding(24.dp), text = status.value)
}
