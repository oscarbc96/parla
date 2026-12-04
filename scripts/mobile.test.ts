import { describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  ANDROID_TARGETS,
  DEFAULT_NDK,
  IOS_TARGETS,
  androidAbi,
  buildNumber,
  exportOptionsPlist,
  findIpa,
  ndkHostTag,
  ndkRoot,
  profileDir,
  workspaceVersion,
} from "./mobile";

describe("mobile targets", () => {
  test("every Android ABI Google Play accepts is built once", () => {
    expect(ANDROID_TARGETS.map((t) => t.abi).sort()).toEqual([
      "arm64-v8a",
      "armeabi-v7a",
      "x86",
      "x86_64",
    ]);
    expect(new Set(ANDROID_TARGETS.map((t) => t.rust)).size).toBe(ANDROID_TARGETS.length);
  });

  test("Android targets carry the NDK clang wrapper they need", () => {
    for (const target of ANDROID_TARGETS) {
      expect(target.clang).toContain("21-clang");
      expect(androidAbi(target.rust)).toBe(target.abi);
    }
    expect(androidAbi("aarch64-apple-ios")).toBeUndefined();
  });

  test("iOS covers device and both simulator architectures", () => {
    expect([...IOS_TARGETS]).toEqual([
      "aarch64-apple-ios",
      "aarch64-apple-ios-sim",
      "x86_64-apple-ios",
    ]);
  });
});

describe("paths", () => {
  test("the mobile profile is distinct from debug and release", () => {
    expect(profileDir("debug")).toBe("debug");
    expect(profileDir("release")).toBe("release");
    expect(profileDir("mobile")).toBe("mobile");
  });

  test("both shells take the workspace version", () => {
    expect(workspaceVersion()).toMatch(/^\d+\.\d+\.\d+$/);
  });

  test("the App Store plist names the team and signs automatically", () => {
    const plist = exportOptionsPlist("TEAM123");
    expect(plist).toContain("<string>app-store-connect</string>");
    expect(plist).toContain("<string>TEAM123</string>");
    expect(plist).toContain("<string>automatic</string>");
  });

  test("the build number comes from PARLA_BUILD_NUMBER and defaults to 1", () => {
    const previous = process.env.PARLA_BUILD_NUMBER;
    delete process.env.PARLA_BUILD_NUMBER;
    expect(buildNumber()).toBe("1");
    process.env.PARLA_BUILD_NUMBER = "42";
    expect(buildNumber()).toBe("42");
    if (previous === undefined) delete process.env.PARLA_BUILD_NUMBER;
    else process.env.PARLA_BUILD_NUMBER = previous;
  });

  test("the NDK host toolchain follows the host OS", () => {
    expect(ndkHostTag("darwin")).toBe("darwin-x86_64");
    expect(ndkHostTag("linux")).toBe("linux-x86_64");
    expect(() => ndkHostTag("win32")).toThrow("no Android NDK host toolchain");
  });

  test("the exported IPA is found under the export directory", () => {
    const dir = mkdtempSync(join(tmpdir(), "parla-ipa-"));
    mkdirSync(join(dir, "Parla"), { recursive: true });
    const ipa = join(dir, "Parla", "Parla.ipa");
    writeFileSync(ipa, "ipa");
    expect(findIpa(dir)).toBe(ipa);
    expect(findIpa(mkdtempSync(join(tmpdir(), "parla-empty-")))).toBeUndefined();
  });

  test("an explicit NDK wins, then the SDK default, then an actionable error", () => {
    const explicit = mkdtempSync(join(tmpdir(), "parla-ndk-"));
    expect(ndkRoot({ ANDROID_NDK_HOME: explicit })).toBe(explicit);

    const sdk = mkdtempSync(join(tmpdir(), "parla-sdk-"));
    mkdirSync(join(sdk, "ndk", DEFAULT_NDK), { recursive: true });
    expect(ndkRoot({ ANDROID_SDK_ROOT: sdk })).toBe(join(sdk, "ndk", DEFAULT_NDK));

    expect(() => ndkRoot({})).toThrow("Android NDK not found");
  });
});
