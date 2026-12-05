// The bridge stamp: release-please releases an app only for commits that touch
// files under its own path, so a hash of the shared bridge inputs is committed
// into each app (apps/*/bridge.sha256).
import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { $ } from "bun";
import { STAMP_FILES, bridgeInputs, checkStamps, computeStamp, writeStamps } from "./mobile-bridge-stamp";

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

  test("the hk step globs cover every derived input", async () => {
    const hk = readFileSync(join(root, "hk.pkl"), "utf8");
    const step = hk.slice(hk.indexOf('["mobile_bridge_stamp"]'));
    const globs = [...step.slice(0, step.indexOf("}")).matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    const inputs = await bridgeInputs(root);
    for (const c of inputs.crates) expect(globs, c).toContain(`${c}/**`);
    for (const f of inputs.files) expect(globs, f).toContain(f);
  });

  test("a temp repo derives crates through path dependencies and ignores other crates", async () => {
    const dir = fixture();
    await gitInit(dir);
    const inputs = await bridgeInputs(dir);
    expect(inputs.crates).toEqual(["crates/core/settings", "crates/mobile/ffi"]);
    expect(inputs.files).toEqual(["assets/a.json"]);
  });

  test("both apps carry the same stamp and the repo's stamps are current", async () => {
    const stamp = await computeStamp(root);
    expect(STAMP_FILES).toEqual(["apps/ios/bridge.sha256", "apps/android/bridge.sha256"]);
    const lines = STAMP_FILES.map((f) => readFileSync(join(root, f), "utf8").split("\n").filter((l) => !l.startsWith("#") && l));
    expect(lines[0]).toEqual([stamp]);
    expect(lines[1]).toEqual([stamp]);
    expect(await checkStamps(root)).toEqual([]);
  });

  test("a stale stamp fails the check until it is rewritten", async () => {
    const dir = fixture();
    await gitInit(dir);
    expect((await checkStamps(dir)).length).toBe(2);
    await writeStamps(dir);
    expect(await checkStamps(dir)).toEqual([]);
    writeFileSync(join(dir, "crates/core/settings/src/lib.rs"), "pub fn g() {}\n");
    expect((await checkStamps(dir)).length).toBe(2);
    await writeStamps(dir);
    expect(await checkStamps(dir)).toEqual([]);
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
