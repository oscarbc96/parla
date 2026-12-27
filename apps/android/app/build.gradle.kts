plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The Play release job decodes its keystore and exports these; a local build
// without them stays unsigned.
val releaseKeystore = System.getenv("PARLA_ANDROID_KEYSTORE")

android {
    namespace = "com.justparla.parla"
    compileSdk = 37
    compileSdkMinor = 2

    defaultConfig {
        applicationId = "com.justparla.parla"
        minSdk = 24
        targetSdk = 37
        versionCode = (providers.gradleProperty("parlaVersionCode").orNull ?: "1").toInt()
        // `mise run mobile:android:app` passes the workspace version.
        versionName = providers.gradleProperty("parlaVersion")
            .orElse(rootProject.file("version.txt").takeIf { it.isFile }?.readText()?.trim() ?: "0.0.0")
            .get()
    }

    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = System.getenv("PARLA_ANDROID_STORE_PASSWORD")
                keyAlias = System.getenv("PARLA_ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("PARLA_ANDROID_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            if (releaseKeystore != null) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    buildFeatures {
        compose = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    // Built-in Kotlin defaults jvmTarget to targetCompatibility.

    // `mise run mobile:android` writes one libparla_ffi.so per ABI here.
    sourceSets["main"].jniLibs.srcDir("src/main/jniLibs")

    packaging {
        resources.excludes += "/META-INF/{AL2.0,LGPL2.1}"
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2026.12.00")
    implementation(composeBom)
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.browser:browser:1.10.0")
    implementation("androidx.webkit:webkit:1.18.0")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-core")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("com.airbnb.android:lottie-compose:6.7.1")
    // UniFFI's Kotlin backend loads libparla_ffi.so through JNA.
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    debugImplementation("androidx.compose.ui:ui-tooling")
    testImplementation("junit:junit:4.13.2")
}
