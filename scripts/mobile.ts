#!/usr/bin/env bun
/**
 * Mobile pipelines for the native Parla clients.
 *
 *   bun scripts/mobile.ts check     host build + Swift/Kotlin bindings (no SDKs)
 *   bun scripts/mobile.ts ios       XCFramework + Swift bindings for iOS
 *   bun scripts/mobile.ts android   .so per ABI + Kotlin bindings for Android
 *   bun scripts/mobile.ts ios-app   XcodeGen project and an unsigned simulator build
 *   bun scripts/mobile.ts android-app  Gradle `assembleDebug`
 *
 * The Rust sources are the single implementation: this script only
 * cross-compiles `crates/ffi` and runs `uniffi-bindgen`, so a new record or
 * method shows up in both native apps without hand-written glue.
 */
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";

export const ROOT = resolve(import.meta.dir, "..");
export const IOS_DEVICE = "aarch64-apple-ios";
export const IOS_SIM_ARM = "aarch64-apple-ios-sim";
export const IOS_SIM_INTEL = "x86_64-apple-ios";
export const IOS_TARGETS = [IOS_DEVICE, IOS_SIM_ARM, IOS_SIM_INTEL] as const;

export type AndroidTarget = {
  rust: string;
  abi: string;
  clang: string;
  ar: string;
};

/** The four Android ABIs Google Play accepts, with the NDK clang wrapper each needs. */
export const ANDROID_TARGETS: AndroidTarget[] = [
  { rust: "aarch64-linux-android", abi: "arm64-v8a", clang: "aarch64-linux-android21-clang", ar: "llvm-ar" },
  {
    rust: "armv7-linux-androideabi",
    abi: "armeabi-v7a",
    clang: "armv7a-linux-androideabi21-clang",
    ar: "llvm-ar",
  },
  { rust: "x86_64-linux-android", abi: "x86_64", clang: "x86_64-linux-android21-clang", ar: "llvm-ar" },
  { rust: "i686-linux-android", abi: "x86", clang: "i686-linux-android21-clang", ar: "llvm-ar" },
];

export const DEFAULT_NDK = "27.2.12479018";
const PROFILE = process.env.PARLA_MOBILE_PROFILE === "debug" ? "debug" : "mobile";
const BINDGEN_OUT = join(ROOT, "target/mobile/bindings");

export function profileDir(profile = PROFILE): string {
  return profile === "debug" ? "debug" : profile === "release" ? "release" : "mobile";
}

export function artifactDir(target: string, profile = PROFILE): string {
  return join(ROOT, "target", target, profileDir(profile));
}

export function hostLibPath(profile = PROFILE): string {
  const ext = process.platform === "darwin" ? "dylib" : process.platform === "win32" ? "dll" : "so";
  return join(ROOT, "target", profileDir(profile), `libparla_ffi.${ext}`);
}

/** The desktop and both native shells ship the same workspace version. */
export function workspaceVersion(): string {
  const manifest = readFileSync(join(ROOT, "Cargo.toml"), "utf8");
  const match = manifest.match(/\[workspace\.package\][\s\S]*?\nversion\s*=\s*"([^"]+)"/);
  if (!match) throw new Error("Cargo.toml has no [workspace.package] version");
  return match[1];
}

/** App Store and Play require a build number that grows within a version. */
export function buildNumber(): string {
  return process.env.PARLA_BUILD_NUMBER || "1";
}

/** `xcodebuild -exportArchive` needs an App Store export options plist. */
export function exportOptionsPlist(team: string): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>method</key>
  <string>app-store-connect</string>
  <key>signingStyle</key>
  <string>automatic</string>
  <key>teamID</key>
  <string>${team}</string>
  <key>uploadSymbols</key>
  <true/>
  <key>destination</key>
  <string>export</string>
</dict>
</plist>
`;
}

export function androidAbi(target: string): string | undefined {
  return ANDROID_TARGETS.find((t) => t.rust === target)?.abi;
}

export function ndkHostTag(platform = process.platform): string {
  if (platform === "darwin") return "darwin-x86_64";
  if (platform === "linux") return "linux-x86_64";
  throw new Error(`no Android NDK host toolchain for ${platform}`);
}

export function ndkRoot(env: Record<string, string | undefined> = process.env): string {
  const explicit = env.ANDROID_NDK_HOME || env.ANDROID_NDK_ROOT;
  if (explicit && existsSync(explicit)) return explicit;
  const sdk = env.ANDROID_SDK_ROOT || env.ANDROID_HOME;
  const version = env.ANDROID_NDK_VERSION || DEFAULT_NDK;
  if (sdk) {
    const candidate = join(sdk, "ndk", version);
    if (existsSync(candidate)) return candidate;
  }
  throw new Error(
    `Android NDK not found. Set ANDROID_NDK_HOME or install NDK ${version} under ANDROID_SDK_ROOT/ndk.`,
  );
}

type RunOptions = {
  cwd?: string;
  env?: Record<string, string | undefined>;
  capture?: boolean;
};

export function run(cmd: string, args: string[], options: RunOptions = {}): string {
  if (process.env.PARLA_MOBILE_VERBOSE) console.log(`$ ${cmd} ${args.join(" ")}`);
  const result = Bun.spawnSync([cmd, ...args], {
    cwd: options.cwd ?? ROOT,
    env: { ...process.env, ...(options.env ?? {}) },
    stdout: options.capture ? "pipe" : "inherit",
    stderr: options.capture ? "pipe" : "inherit",
  });
  if (result.exitCode !== 0) {
    const stderr = options.capture ? result.stderr.toString() : "";
    throw new Error(`${cmd} ${args.join(" ")} failed (${result.exitCode})${stderr ? `\n${stderr}` : ""}`);
  }
  return options.capture ? result.stdout.toString() : "";
}

function installedTargets(): Set<string> {
  return new Set(
    run("rustup", ["target", "list", "--installed"], { capture: true })
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean),
  );
}

export function ensureTargets(targets: readonly string[]): void {
  const installed = installedTargets();
  const missing = targets.filter((target) => !installed.has(target));
  if (missing.length > 0) run("rustup", ["target", "add", ...missing]);
}

function cargoBuild(target?: string, profile = PROFILE): void {
  const args = ["build", "-p", "ffi", "--lib", "--profile", profileDir(profile)];
  if (target) args.push("--target", target);
  run("cargo", args);
}

function bindgen(language: "swift" | "kotlin", outDir: string, profile = PROFILE): void {
  run("cargo", [
    "run",
    "-q",
    "-p",
    "ffi",
    "--features",
    "cli",
    "--bin",
    "uniffi-bindgen",
    "--",
    "generate",
    "--library",
    hostLibPath(profile),
    "--language",
    language,
    "--out-dir",
    outDir,
  ]);
}

function cleanDir(path: string): void {
  rmSync(path, { recursive: true, force: true });
  mkdirSync(path, { recursive: true });
}

/** Host build, then Swift and Kotlin into `target/mobile/bindings`. Needs no Xcode or NDK. */
export function check(): void {
  cargoBuild(undefined, "mobile");
  const swift = join(BINDGEN_OUT, "swift");
  const kotlin = join(BINDGEN_OUT, "kotlin");
  cleanDir(swift);
  cleanDir(kotlin);
  bindgen("swift", swift);
  bindgen("kotlin", kotlin);
  const expected = [join(swift, "ParlaKit.swift"), join(swift, "ParlaFFI.h"), join(kotlin, "com/justparla/parla/core/parla.kt")];
  for (const file of expected) {
    if (!existsSync(file)) throw new Error(`uniffi-bindgen did not write ${file}`);
  }
  console.log(`bindings: ${expected.map((f) => f.replace(`${ROOT}/`, "")).join(", ")}`);
}

/** Builds the iOS slices, an XCFramework and the Swift bindings the app imports. */
export function ios(): void {
  ensureTargets(IOS_TARGETS);
  const headers = join(ROOT, "target/mobile/ios/headers");
  cleanDir(headers);
  // The bindings are generated from a host build: the metadata is identical on
  // every slice, and a dylib is what `--library` reads most reliably.
  cargoBuild(undefined, "mobile");
  bindgen("swift", headers, "mobile");

  const sources = join(ROOT, "apps/ios/ParlaCore/Sources/ParlaKit");
  mkdirSync(sources, { recursive: true });
  cpSync(join(headers, "ParlaKit.swift"), join(sources, "ParlaKit.swift"));
  // SwiftPM only reads a binary target's clang module from `module.modulemap`;
  // XCFramework headers keep the file name UniFFI chose.
  renameSync(join(headers, "ParlaFFI.modulemap"), join(headers, "module.modulemap"));
  // The Swift source belongs to the package target, not the C header slice.
  rmSync(join(headers, "ParlaKit.swift"), { force: true });

  for (const target of IOS_TARGETS) cargoBuild(target, "mobile");

  const simulator = join(ROOT, "target/mobile/ios/libparla_ffi-simulator.a");
  mkdirSync(join(ROOT, "target/mobile/ios"), { recursive: true });
  run("lipo", [
    "-create",
    join(artifactDir(IOS_SIM_ARM), "libparla_ffi.a"),
    join(artifactDir(IOS_SIM_INTEL), "libparla_ffi.a"),
    "-output",
    simulator,
  ]);

  const framework = join(ROOT, "apps/ios/ParlaCore/ParlaFFI.xcframework");
  rmSync(framework, { recursive: true, force: true });
  run("xcodebuild", [
    "-create-xcframework",
    "-library",
    join(artifactDir(IOS_DEVICE), "libparla_ffi.a"),
    "-headers",
    headers,
    "-library",
    simulator,
    "-headers",
    headers,
    "-output",
    framework,
  ]);
  console.log(`iOS: ${framework}`);
}

/** Builds every Android ABI, copies the libraries into the Gradle project and writes Kotlin. */
export function android(): void {
  ensureTargets(ANDROID_TARGETS.map((t) => t.rust));
  const ndk = ndkRoot();
  const toolchain = join(ndk, "toolchains/llvm/prebuilt", ndkHostTag(), "bin");
  if (!existsSync(toolchain)) throw new Error(`NDK toolchain not found at ${toolchain}`);

  // Bindings come from the host build, exactly as on iOS.
  cargoBuild(undefined, "mobile");

  const jni = join(ROOT, "apps/android/app/src/main/jniLibs");
  cleanDir(jni);
  for (const target of ANDROID_TARGETS) {
    const clang = join(toolchain, target.clang);
    const ar = join(toolchain, target.ar);
    if (!existsSync(clang)) throw new Error(`NDK clang not found at ${clang}`);
    const key = target.rust.toUpperCase().replaceAll("-", "_");
    const env: Record<string, string> = {
      [`CARGO_TARGET_${key}_LINKER`]: clang,
      [`CC_${target.rust}`]: clang,
      [`AR_${target.rust}`]: ar,
      [`RANLIB_${target.rust}`]: ar,
      [`CARGO_TARGET_${key}_AR`]: ar,
    };
    // The linker and C toolchain must be visible during the build, not only
    // to the final link, because build scripts (cc) probe the compiler.
    cargoBuildWithEnv(target.rust, env);
    const abiDir = join(jni, target.abi);
    mkdirSync(abiDir, { recursive: true });
    cpSync(join(artifactDir(target.rust), "libparla_ffi.so"), join(abiDir, "libparla_ffi.so"));
  }

  const kotlin = join(ROOT, "apps/android/app/src/main/java");
  const generated = join(kotlin, "com/justparla/parla/core");
  rmSync(generated, { recursive: true, force: true });
  mkdirSync(generated, { recursive: true });
  bindgen("kotlin", kotlin, "mobile");
  console.log(`Android: ${jni}`);
}

function cargoBuildWithEnv(target: string, env: Record<string, string>): void {
  run("cargo", ["build", "-p", "ffi", "--lib", "--profile", profileDir(), "--target", target], { env });
}

export function iosApp(): void {
  run("xcodegen", ["generate"], { cwd: join(ROOT, "apps/ios") });
  run("xcodebuild", [
    "-project",
    "Parla.xcodeproj",
    "-scheme",
    "Parla",
    "-sdk",
    "iphonesimulator",
    "-destination",
    "generic/platform=iOS Simulator",
    "-configuration",
    "Debug",
    `MARKETING_VERSION=${workspaceVersion()}`,
    `CURRENT_PROJECT_VERSION=${buildNumber()}`,
    "CODE_SIGNING_ALLOWED=NO",
    "build",
  ], { cwd: join(ROOT, "apps/ios") });
}

/**
 * Archives and exports an App Store IPA. With `ASC_API_KEY_PATH` set, Xcode uses
 * the App Store Connect API key for automatic signing and `altool` uploads the
 * IPA to TestFlight; without it the task stops after the export for local
 * inspection.
 */
export function iosStore(): void {
  const team = process.env.APPLE_TEAM_ID;
  if (!team) throw new Error("APPLE_TEAM_ID is required for an App Store build");
  const out = join(ROOT, "target/mobile/ios-store");
  const archive = join(out, "Parla.xcarchive");
  const exported = join(out, "export");
  const plist = join(out, "ExportOptions.plist");
  cleanDir(out);

  const auth = process.env.ASC_API_KEY_PATH
    ? [
        "-authenticationKeyPath",
        process.env.ASC_API_KEY_PATH,
        "-authenticationKeyID",
        process.env.ASC_KEY_ID || "",
        "-authenticationKeyIssuerID",
        process.env.ASC_ISSUER_ID || "",
      ]
    : [];
  const signing = [...auth, "-allowProvisioningUpdates"];

  run("xcodegen", ["generate"], { cwd: join(ROOT, "apps/ios") });
  run(
    "xcodebuild",
    [
      "archive",
      "-project",
      "Parla.xcodeproj",
      "-scheme",
      "Parla",
      "-configuration",
      "Release",
      "-destination",
      "generic/platform=iOS",
      "-archivePath",
      archive,
      `DEVELOPMENT_TEAM=${team}`,
      `MARKETING_VERSION=${workspaceVersion()}`,
      `CURRENT_PROJECT_VERSION=${buildNumber()}`,
      ...signing,
    ],
    { cwd: join(ROOT, "apps/ios") },
  );

  writeFileSync(plist, exportOptionsPlist(team));
  run(
    "xcodebuild",
    [
      "-exportArchive",
      "-archivePath",
      archive,
      "-exportOptionsPlist",
      plist,
      "-exportPath",
      exported,
      ...signing,
    ],
    { cwd: join(ROOT, "apps/ios") },
  );

  const ipa = findIpa(exported);
  if (!ipa) throw new Error(`xcodebuild exported no .ipa under ${exported}`);
  if (process.env.ASC_API_KEY_PATH) {
    run("xcrun", [
      "altool",
      "--upload-app",
      "--type",
      "ios",
      "--file",
      ipa,
      "--apiKey",
      process.env.ASC_KEY_ID || "",
      "--apiIssuer",
      process.env.ASC_ISSUER_ID || "",
    ]);
  }
  console.log(`iOS IPA: ${ipa}`);
}

export function findIpa(dir: string): string | undefined {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      const nested = findIpa(path);
      if (nested) return nested;
    } else if (entry.name.endsWith(".ipa")) {
      return path;
    }
  }
  return undefined;
}

export function androidApp(): void {
  const gradle = process.env.PARLA_GRADLE || "gradle";
  run(gradle, ["--no-daemon", `-PparlaVersion=${workspaceVersion()}`, ":app:assembleDebug"], {
    cwd: join(ROOT, "apps/android"),
  });
}

/** Release APK and AAB; signed when the keystore environment is present. */
export function androidRelease(): void {
  const gradle = process.env.PARLA_GRADLE || "gradle";
  run(
    gradle,
    [
      "--no-daemon",
      `-PparlaVersion=${workspaceVersion()}`,
      `-PparlaVersionCode=${buildNumber()}`,
      ":app:assembleRelease",
      ":app:bundleRelease",
    ],
    { cwd: join(ROOT, "apps/android") },
  );
}

function main(): void {
  const command = process.argv[2];
  switch (command) {
    case "check":
      check();
      return;
    case "ios":
      ios();
      return;
    case "android":
      android();
      return;
    case "ios-app":
      iosApp();
      return;
    case "android-app":
      androidApp();
      return;
    case "android-release":
      androidRelease();
      return;
    case "ios-store":
      iosStore();
      return;
    default:
      console.error(
        "usage: bun scripts/mobile.ts <check|ios|android|ios-app|ios-store|android-app|android-release>",
      );
      process.exit(2);
  }
}

if (import.meta.main) main();
