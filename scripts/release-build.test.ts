// Covers mise-tasks/release/version-check.
import { describe, expect, test } from "bun:test";
import { join } from "node:path";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";

const root = join(import.meta.dir, "..");

function run(args: string[], cwd = root) {
  const p = Bun.spawnSync(args, { cwd, stdout: "pipe", stderr: "pipe" });
  return {
    code: p.exitCode,
    stdout: new TextDecoder().decode(p.stdout),
    stderr: new TextDecoder().decode(p.stderr),
  };
}

describe("release:version-check", () => {
  test("version-check accepts desktop-v<version> only: rejects a different version, the old v tag, a missing prefix, a plugin tag and an rc suffix the crate lacks", () => {
    const meta = run(["cargo", "metadata", "--no-deps", "--format-version", "1"]);
    expect(meta.code).toBe(0);
    const version = (JSON.parse(meta.stdout).packages as { name: string; version: string }[]).find(
      (p) => p.name === "parla",
    )!.version;

    // One cargo run for the whole test; the task reads the metadata saved
    // here, so the cases do not depend on how fast cargo is.
    const saved = join(mkdtempSync(join(tmpdir(), "version-check-")), "metadata.json");
    writeFileSync(saved, meta.stdout);
    const check = (...args: string[]) =>
      run(["env", `PARLA_CARGO_METADATA_FILE=${saved}`, "mise-tasks/release/version-check", ...args]);

    const ok = check(`desktop-v${version}`);
    expect(ok.code).toBe(0);

    const badVersion = check("desktop-v9.9.9");
    expect(badVersion.code).not.toBe(0);

    // mise forwards a literal "--" before the tag.
    const forwarded = check("--", `desktop-v${version}`);
    expect(forwarded.code).toBe(0);

    const missingV = check(version);
    expect(missingV.code).not.toBe(0);

    const oldTag = check(`v${version}`);
    expect(oldTag.code).not.toBe(0);

    const pluginTag = check(`client-plugin-giphy-v${version}`);
    expect(pluginTag.code).not.toBe(0);

    const rc = check(`desktop-v${version}-rc.1`);
    expect(rc.code).not.toBe(0);
  }, 30_000);
});

describe("release workflows", () => {
  const workflow = (name: string) => readFileSync(join(import.meta.dir, "..", ".github/workflows", name), "utf8");
  test("tag builds and the version come from desktop-v tags only", () => {
    const build = workflow("release-build.yml");
    expect(build).not.toMatch(/refs\/tags\/v/);
    expect(build).not.toContain("REF_NAME#v}");
    expect(build).toContain("startsWith(github.ref, 'refs/tags/desktop-v')");
    expect(build).toContain('echo "VERSION=${REF_NAME#desktop-v}" >> "$GITHUB_ENV"');
    const release = workflow("release.yml");
    expect(release).not.toMatch(/tags `v\*`/);
  });
});
