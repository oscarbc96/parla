plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The Play release job decodes its keystore and exports these; a local build
// without them stays unsigned.
val releaseKeystore = System.getenv("PARLA_ANDROID_KEYSTORE")

android {
    namespace = "com.justparla.parla"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.justparla.parla"
        minSdk = 24
        targetSdk = 35
        versionCode = (providers.gradleProperty("parlaVersionCode").orNull ?: "1").toInt()
        // `mise run mobile:android:app` passes the workspace version.
        versionName = providers.gradleProperty("parlaVersion").orElse("0.0.0").get()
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

    kotlinOptions {
        jvmTarget = "17"
    }

    // `mise run mobile:android` writes one libparla_ffi.so per ABI here.
    sourceSets["main"].jniLibs.srcDir("src/main/jniLibs")

    packaging {
        resources.excludes += "/META-INF/{AL2.0,LGPL2.1}"
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui-tooling-preview")
    // UniFFI's Kotlin backend loads libparla_ffi.so through JNA.
    implementation("net.java.dev.jna:jna:5.15.0@aar")
    debugImplementation("androidx.compose.ui:ui-tooling")
}
