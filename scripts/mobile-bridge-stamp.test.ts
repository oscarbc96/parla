// The bridge stamp: release-please releases an app only for commits that touch
// files under its own path, so a hash of the shared bridge inputs is committed
// into each app (apps/*/bridge.sha256).
import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { $ } from "bun";
import { STAMP_FILES, bridgeInputs, computeStamp, stampContents, writeStamps } from "./mobile-bridge-stamp";

const root = join(import.meta.dir, "..");

function fixture(): string {
  const dir = mkdtempSync(join(tmpdir(), "stamp-"));
  const put = (p: string, body: string) => {
    mkdirSync(dirname(join(dir, p)), { recursive: true });
    writeFileSync(join(dir, p), body);
  };
  put("crates/mobile/ffi/Cargo.toml", '[package]\nname="ffi"\n[dependencies]\nsettings={path="../../core/settings"}\n');
  put("crates/mobile/ffi/src/lib.rs", 'const A: &str = include_str!("../../../../assets/a.json");\n');
  put("crates/core/settings/Cargo.toml", '[package]\nname="settings"\n');
  put("crates/core/settings/src/lib.rs", "pub fn f() {}\n");
  put("crates/core/other/Cargo.toml", '[package]\nname="other"\n');
  put("assets/a.json", "{}\n");
  put("apps/ios/version.txt", "0.0.1\n");
  put("apps/android/version.txt", "0.0.1\n");
  return dir;
}
async function gitInit(dir: string) {
  await $`git init -q && git add -A`.cwd(dir).quiet();
}

describe("mobile bridge stamp", () => {
  test("the derived inputs are the bridge crates and the files they compile in", async () => {
    const inputs = await bridgeInputs(root);
    expect(inputs.crates).toEqual(expect.arrayContaining(["crates/mobile/ffi", "crates/core/settings", "crates/core/i18n"]));
    expect(inputs.files).toEqual(
      expect.arrayContaining([
        "assets/settings/default.json",
        "assets/settings/initial_user_settings.jsonc",
        "i18n/locales.toml",
      ]),
    );
  });

  test("a temp repo derives crates through path dependencies and ignores other crates", async () => {
    const dir = fixture();
    await gitInit(dir);
    const inputs = await bridgeInputs(dir);
    expect(inputs.crates).toEqual(["crates/core/settings", "crates/mobile/ffi"]);
    expect(inputs.files).toEqual(["assets/a.json"]);
  });

  test("both apps get the same stamp content, which follows the bridge", async () => {
    const dir = fixture();
    await gitInit(dir);
    expect(STAMP_FILES).toEqual(["apps/ios/bridge.sha256", "apps/android/bridge.sha256"]);
    const before = await stampContents(dir);
    expect(Object.keys(before)).toEqual(STAMP_FILES);
    expect(before[STAMP_FILES[0]]).toBe(before[STAMP_FILES[1]]);
    expect(before[STAMP_FILES[0]]).toContain(await computeStamp(dir));
    await writeStamps(dir);
    expect(readFileSync(join(dir, STAMP_FILES[1]), "utf8")).toBe(before[STAMP_FILES[1]]);
    writeFileSync(join(dir, "crates/core/settings/src/lib.rs"), "pub fn g() {}\n");
    expect((await stampContents(dir))[STAMP_FILES[0]]).not.toBe(before[STAMP_FILES[0]]);
  });

  test("untracked files and unrelated crates do not move the stamp", async () => {
    const dir = fixture();
    await gitInit(dir);
    const before = await computeStamp(dir);
    writeFileSync(join(dir, "crates/core/settings/untracked.rs"), "x");
    expect(await computeStamp(dir)).toBe(before);
    writeFileSync(join(dir, "crates/core/other/Cargo.toml"), "changed");
    await $`git add crates/core/other`.cwd(dir).quiet();
    expect(await computeStamp(dir)).toBe(before);
    writeFileSync(join(dir, "assets/a.json"), '{"a":1}');
    await $`git add assets`.cwd(dir).quiet();
    expect(await computeStamp(dir)).not.toBe(before);
  });
});
