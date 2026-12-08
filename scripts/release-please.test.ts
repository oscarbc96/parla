// Covers release-please-config.json, the release manifest and the workspace versions.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const read = (p: string) => readFileSync(join(root, p), "utf8");
const config = JSON.parse(read("release-please-config.json"));
const manifest = JSON.parse(read(".release-please-manifest.json"));
const cargo = Bun.TOML.parse(read("Cargo.toml")) as any;
const lock = Bun.TOML.parse(read("Cargo.lock")) as any;

describe("release-please config", () => {
  test("changelog sections show feat, fix, perf and docs and hide the rest", () => {
    const visible = config["changelog-sections"]
      .filter((s: any) => !s.hidden)
      .map((s: any) => s.type)
      .sort();
    expect(visible).toEqual(["docs", "feat", "fix", "perf", "revert"]);
    const hidden = config["changelog-sections"]
      .filter((s: any) => s.hidden)
      .map((s: any) => s.type)
      .sort();
    expect(hidden).toEqual(["build", "chore", "ci", "refactor", "test"]);
  });
  test("app tags are desktop-vX.Y.Z; draft and force-tag-creation are on", () => {
    expect(config["release-type"]).toBe("simple");
    expect(config["include-v-in-tag"]).toBe(true);
    expect(config["include-component-in-tag"]).toBeUndefined();
    const app = config.packages["."];
    expect(app.component).toBe("desktop");
    expect(app["include-component-in-tag"]).toBe(true);
    expect(config["tag-separator"] ?? "-").toBe("-");
    expect(config.draft).toBe(true);
    expect(config["force-tag-creation"]).toBe(true);
  });
  test("before 1.0 every release is a patch: a feat bumps 0.0.x, a breaking change bumps 0.x.0", () => {
    // Owner decision 2026-12-02: release everything as patch 0.0.X until the
    // final release.
    expect(config["bump-minor-pre-major"]).toBe(true);
    expect(config["bump-patch-for-minor-pre-major"]).toBe(true);
  });
  test("stable phase: no prerelease keys", () => {
    for (const k of ["prerelease", "versioning", "prerelease-type", "release-as"]) {
      expect(config[k]).toBeUndefined();
    }
  });
  test("a release-as pin is only ever for a version not shipped yet", () => {
    expect(config.packages["."]["initial-version"]).toBe("0.0.1");
    // The manifest moves with every release: it holds a plain x.y.z version
    // no lower than the initial one.
    const shipped = (JSON.parse(readFileSync(join(root, ".release-please-manifest.json"), "utf8")) as any)["."];
    expect(shipped).toMatch(/^\d+\.\d+\.\d+$/);
    const parts = (v: string) => v.split(".").map(Number);
    const cmp = (x: string, y: string) => {
      const [a, b] = [parts(x), parts(y)];
      return a[0] - b[0] || a[1] - b[1] || a[2] - b[2];
    };
    expect(cmp(shipped, "0.0.1")).toBeGreaterThanOrEqual(0);
    // A pin chooses the next version (pre-1.0 a feat would otherwise bump the
    // minor). Once that version ships the pin is stale and must go, or every
    // later release would propose it again.
    const pin = config.packages["."]["release-as"];
    if (pin !== undefined) {
      expect(pin).toMatch(/^\d+\.\d+\.\d+$/);
      expect(cmp(pin, shipped)).toBeGreaterThan(0);
    }
  });
  test("no bootstrap-sha: the repo has no earlier release history to skip", () => {
    expect(config["bootstrap-sha"]).toBeUndefined();
  });
  test("last-release-sha is the v0.0.7 release commit, the last one before desktop-v tags", () => {
    // release-please finds no earlier desktop-v tag, so it starts the
    // changelog after this commit (chore(main): release 0.0.7, #299).
    expect(config["last-release-sha"]).toBe("7ac63580418fa9fc7653cb3f0033abc20b2e368c");
  });
});

const VENDORED = new Set(["gpui-fast", "gpui-fast-web"]);

describe("versions", () => {
  test("manifest version equals the workspace version and every Cargo.lock workspace member", () => {
    const v = cargo.workspace.package.version;
    expect(manifest["."]).toBe(v);
    // The vendored GPUI Fast crates (third_party/gpui) are sourceless but keep upstream versions.
    const members = lock.package.filter((p: any) => !p.source && !VENDORED.has(p.name));
    expect(members.length).toBeGreaterThan(0);
    for (const p of members) expect(p.version).toBe(v);
  });
  test("extra-files target the workspace version and sourceless lock packages", () => {
    // `@.name.value` is the tagged TOML parser form release-please evaluates (checked against
    // release-please 17.6.0: 35 versions bumped, the vendored crates untouched).
    const files = config.packages["."]["extra-files"];
    expect(files).toContainEqual({
      type: "toml",
      path: "Cargo.toml",
      jsonpath: "$.workspace.package.version",
    });
    expect(files).toContainEqual({
      type: "toml",
      path: "Cargo.lock",
      jsonpath:
        "$.package[?(!@.source && @.name.value != 'gpui-fast' && @.name.value != 'gpui-fast-web')].version",
    });
  });
});
