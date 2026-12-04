# Native mobile clients

Parla's native clients are thin Swift/SwiftUI and Kotlin/Jetpack Compose shells
over the same provider-neutral core as the desktop app. The bridge lives in
`crates/ffi`; [UniFFI](https://mozilla.github.io/uniffi-rs/) generates the Swift
and Kotlin bindings from its exported types, so there is no hand-written FFI
glue and no second implementation of the model.

The screens are placeholders on purpose. The pipeline, the headers, the
generated bindings and the two app projects are wired; filling them in is the
next slice.

## Layout

```
crates/ffi/                 Rust bridge (UniFFI exports, no GPUI, no provider)
apps/ios/                   Swift Package (ParlaCore) + XcodeGen project (ParlaApp)
apps/android/               Gradle project + Jetpack Compose activity
scripts/mobile.ts           Cross-compile and binding generation
scripts/mobile.test.ts      Pipeline helper tests
.github/workflows/mobile.yml
```

App icons are committed: iOS gets a light and a transparent dark `AppIcon`
variation, Android gets legacy light/dark mipmaps plus an adaptive icon with a
light/dark background and a monochrome layer. `mise run mobile:icons`
regenerates them from `assets/icons/app/Parla.icon`.

Generated files are gitignored and recreated by the tasks below:

- `apps/ios/ParlaCore/ParlaFFI.xcframework`
- `apps/ios/ParlaCore/Sources/ParlaKit/ParlaKit.swift`
- `apps/ios/Parla.xcodeproj`
- `apps/android/app/src/main/jniLibs/<abi>/libparla_ffi.so`
- `apps/android/app/src/main/java/com/justparla/parla/core/parla.kt`

## Tasks

```sh
mise run mobile:test     # cargo test -p ffi
mise run mobile:icons    # regenerate app icons from the desktop brand mark
mise run mobile:check    # host build and both bindings, needs no SDKs
mise run mobile:ios      # XCFramework and Swift bindings
mise run mobile:android  # one .so per ABI and Kotlin bindings
mise run mobile:ios-project   # regenerate the Xcode project
mise run mobile:ios-app       # unsigned simulator build
mise run mobile:android-app   # Gradle assembleDebug
mise run mobile:android-release  # release APK and AAB (signed with keystore env)
mise run mobile:ios-store     # archive + export IPA, upload with ASC_API_KEY_PATH
```

`mobile:check` is the quick loop while adding API. It is the only task the
`bindings` CI job runs, and it fails before a slow runner starts if the bridge
or either generator regresses.

PR and development builds use the `mobile` Cargo profile (thin LTO). The store
and GitHub release artifacts use `mobile-release` (fat LTO, one codegen unit);
`mobile:android-release` and `mobile:ios-store` select it themselves.

## CI

`.github/workflows/mobile.yml` runs on pull requests that touch the bridge or
the native shells: a host-only bindings job, an iOS XCFramework plus simulator
build, and an Android four-ABI build plus APK. Every tool comes from mise
(Java, Gradle, XcodeGen, the Android command-line tools and Rust); no
`actions/setup-*` is involved.

`.github/workflows/mobile-release.yml` builds the release artifacts and attaches
them to the GitHub Release: `ParlaFFI.xcframework.zip`, `ParlaKit.swift`, the
unsigned release APK and the AAB. `release.yml` dispatches it on the tag that
release-please creates, because a tag made with `GITHUB_TOKEN` starts no
workflow of its own.

## Stores

Store publishing lives in the same `mobile-release.yml`: dispatch it manually
with `store: true` and pick `platform` (`both`, `ios`, `android`) and the Play
`track`. The store jobs use the approved `app-store` and `play-store`
environments, so a branch or tag release never publishes by accident.

### Apple App Store / TestFlight

1. A paid Apple Developer team and an App Store Connect record for
   `com.justparla.parla`.
2. An App Store Connect API key with App Manager access, stored in the
   `app-store` environment as `ASC_KEY_ID`, `ASC_ISSUER_ID`,
   `ASC_PRIVATE_KEY` (the `.p8` contents) and `APPLE_TEAM_ID`.
3. Dispatch **Mobile release** with `store: true`, `platform: ios`. It archives
   the Release build, exports an App Store IPA with automatic signing through
   the API key and uploads it to TestFlight with `altool`. The first build needs
   the App Store listing (screenshots, privacy answers, age rating) before it
   can be submitted; later builds appear in TestFlight automatically.

### Google Play

1. A Play Console app for `com.justparla.parla` and a service account with
   release permissions.
2. A release keystore, stored in the `play-store` environment as
   `ANDROID_KEYSTORE_BASE64`, `ANDROID_STORE_PASSWORD`,
   `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`, plus
   `GOOGLE_PLAY_SERVICE_ACCOUNT_JSON`.
3. Dispatch **Mobile release** with `store: true`, `platform: android` and a
   track. It builds a signed AAB (`versionCode` from the workflow run number)
   and uploads it with the upload-google-play action. The first release also
   needs the Play store listing and a manual rollout.

### Not wired yet

Store listings, screenshots, privacy manifests, iOS distribution certificates
created outside Xcode, phased rollouts and a version bump separate from the
workspace version are still manual. The desktop app already ships `.dmg`,
`.deb` and AppImage through `release-build.yml`; the mobile store jobs only
cover the two native stores.

## Prerequisites

- **iOS:** Xcode 27.2+ with an iOS simulator runtime and Swift 6.4 (the app and package use Swift 6 language mode). `rustup target add` happens in
  the task; `mise` provides XcodeGen.
- **Android:** `mise install` provides JDK 25, Gradle 9.9.3 and the Android
  command-line tools. `mise run mobile:android-sdk` installs `platform-tools`,
  the platform, build-tools and NDK into the mise-owned SDK and sets
  `ANDROID_HOME`/`ANDROID_SDK_ROOT`. The package versions are the
  `ANDROID_NDK_VERSION`, `ANDROID_PLATFORM` and `ANDROID_BUILD_TOOLS` values in
  `mise.toml` `[env]`; override them there (or in the environment) when they
  need to move.

## Adding API

Add records and methods to `crates/ffi/src/lib.rs` with the UniFFI derives and
run `mise run mobile:check`. The next `mobile:ios` / `mobile:android` run
regenerates both bindings; the native shells import the generated types
directly. Keep the crate free of GPUI and provider crates: it must compile for
`aarch64-apple-ios`, `aarch64-linux-android`, `armv7-linux-androideabi`,
`x86_64-linux-android` and `i686-linux-android`.

The bridge currently exposes app metadata, the effective settings as JSON,
workspace layering (`<provider>/<id>`) and comment-preserving settings writes.
The store, provider transport and session loop come next; adding them here
keeps the native clients on the same model as the desktop app.

## Why a separate crate

`crates/ffi` depends on `settings` with `default-features = false`, which keeps
GPUI (and its platform window/audio stack) out of the mobile binary. It does not
depend on `store_sqlite`: SQLCipher's vendored OpenSSL is a separate
cross-compilation problem. The first mobile slice only needs the settings
contract; the store lands behind a feature once its OpenSSL build is verified on
both platforms.
