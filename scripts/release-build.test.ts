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

describe("release:version-check on a beta", () => {
  // A saved `cargo metadata` of a workspace at a beta version, so no cargo run.
  const fake = (version: string) =>
    JSON.stringify({
      workspace_members: ["path+file:///x#parla@1", "path+file:///y#domain@1"],
      packages: [
        { id: "path+file:///x#parla@1", name: "parla", version, source: null },
        { id: "path+file:///y#domain@1", name: "domain", version: "0.0.0", source: null },
      ],
    });
  const check = (version: string, tag: string) => {
    const saved = join(mkdtempSync(join(tmpdir(), "version-check-beta-")), "metadata.json");
    writeFileSync(saved, fake(version));
    return run(["env", `PARLA_CARGO_METADATA_FILE=${saved}`, "mise-tasks/release/version-check", tag]);
  };
  test("accepts desktop-v<x.y.z-beta.n> when the workspace carries that version", () => {
    expect(check("0.0.9-beta.1", "desktop-v0.0.9-beta.1").code).toBe(0);
  });
  test("rejects a beta tag whose number or base differs, and a stable tag on a beta workspace", () => {
    expect(check("0.0.9-beta.1", "desktop-v0.0.9-beta.2").code).not.toBe(0);
    expect(check("0.0.9-beta.1", "desktop-v0.0.10-beta.1").code).not.toBe(0);
    expect(check("0.0.9-beta.1", "desktop-v0.0.9").code).not.toBe(0);
    expect(check("0.0.8", "desktop-v0.0.9-beta.1").code).not.toBe(0);
  });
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

  test("beta tags build through the desktop-v trigger and share one cancelling concurrency group", () => {
    const build = workflow("release-build.yml");
    const w = Bun.YAML.parse(build) as any;
    expect(w.on.push.tags).toEqual(["desktop-v*"]);
    expect(w.concurrency.group).toContain("github.ref_type == 'tag' && contains(github.ref_name, '-beta.') && 'release-build-beta'");
    expect(w.concurrency["cancel-in-progress"]).toContain("contains(github.ref_name, '-beta.')");
    expect(w.concurrency["cancel-in-progress"]).toContain("github.event_name == 'pull_request'");
    // Stable tags and PRs keep their per-ref group.
    expect(w.concurrency.group).toContain("format('release-build-{0}', github.ref)");
  });

  test("publish marks -beta. and -rc. releases as prereleases, never latest", () => {
    const w = Bun.YAML.parse(workflow("release-build.yml")) as any;
    const run = w.jobs.publish.steps.find((s: any) => s.name === "Publish release").run as string;
    expect(run).toContain('[[ "$TAG" == *-rc.* || "$TAG" == *-beta.* ]]');
    expect(run).toContain("gh release edit \"$TAG\" --draft=false --prerelease --latest=false");
    expect(run).toContain('gh release edit "$TAG" --draft=false --latest');
  });
});
