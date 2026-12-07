// The browser app's inputs stamp (scripts/web-input-stamp.ts): the inputs are
// derived from `cargo metadata` for wasm32 (workspace crates and third-party
// locks the parla_web build compiles), the hash follows the content and
// ignores dist, target and the workspace version, and the committed stamp is
// current.
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { buildConfig, extraPaths, graphFromMetadata, inputDirs, lockEntries, stamp, STAMP } from "./web-input-stamp";

const root = join(import.meta.dir, "..");
// The first `cargo metadata` on a cold CI machine downloads every crate.
const COLD = 600_000;

const pkg = (name: string, dir: string | null, version = "1.0.0") => ({
  id: `${name} ${version}`,
  name,
  version,
  source: dir === null ? "registry+https://github.com/rust-lang/crates.io-index" : null,
  manifest_path: `/r/${dir ?? "registry/" + name}/Cargo.toml`,
});
const node = (name: string, deps: [string, string][]) => ({
  id: `${name} 1.0.0`,
  deps: deps.map(([d, kind]) => ({ pkg: `${d} 1.0.0`, dep_kinds: [{ kind: kind === "normal" ? null : kind }] })),
});
const meta = {
  workspace_root: "/r",
  packages: [
    pkg("parla_web", "apps/web"),
    pkg("lib", "crates/lib"),
    pkg("testonly", "crates/testonly"),
    pkg("ext", null),
  ],
  resolve: {
    nodes: [
      node("parla_web", [["lib", "normal"], ["testonly", "dev"]]),
      node("lib", [["ext", "normal"]]),
      node("testonly", []),
      node("ext", []),
    ],
  },
};

describe("web input stamp", () => {
  test("the graph is the transitive normal and build dependencies, dev dependencies excluded", () => {
    const g = graphFromMetadata(meta as any);
    expect(g.dirs).toEqual(["crates/lib"]);
    expect(g.external).toEqual(["ext 1.0.0"]);
  });
  test("lock entries of only the graph's third-party packages, never a workspace version", () => {
    const lock = `[[package]]\nname="ext"\nversion="1.0.0"\nsource="registry+x"\nchecksum="abc"\n\n[[package]]\nname="other"\nversion="2.0.0"\nsource="registry+x"\nchecksum="def"\n\n[[package]]\nname="lib"\nversion="9.9.9"\n`;
    expect(lockEntries(lock, ["ext 1.0.0"])).toEqual(["ext 1.0.0 abc"]);
  });
  test("the real inputs are the web build's crates, never the app or other apps", () => {
    const dirs = inputDirs(root);
    for (const d of ["crates/core/domain", "crates/desktop/components", "crates/desktop/themes", "crates/providers/native/web"]) {
      expect(dirs).toContain(d);
    }
    expect(dirs.some((d) => d.startsWith("apps/"))).toBe(false);
    expect(dirs).not.toContain("crates/core/store_sqlite");
    expect(dirs.some((d) => d.startsWith("crates/server"))).toBe(false);
  }, COLD);
  test("every asset the input crates include is covered by an extra path", () => {
    const covered = extraPaths(root);
    const out = Bun.spawnSync(["git", "-C", root, "grep", "-hoE", "\\.\\./(\\.\\./)+(assets|i18n|docs)/[A-Za-z0-9_./-]+", "--", ...inputDirs(root).map((d) => `${d}/src`)]);
    const refs = [...new Set(out.stdout.toString().split("\n").filter(Boolean))].map((r) => r.replace(/^(\.\.\/)+/, ""));
    expect(refs.length).toBeGreaterThan(0);
    for (const r of refs) expect(covered.some((c) => r === c || r.startsWith(`${c}/`))).toBe(true);
  }, COLD);
  test("extra paths cover the build script, tokens, fonts and locales, not dist or target", () => {
    const paths = extraPaths(root);
    for (const p of ["scripts/web/build.sh", "docs/design/tokens.css", "assets/fonts", "i18n/locales.toml"]) {
      expect(paths).toContain(p);
    }
    expect(paths.some((p) => p.includes("dist") || p.includes("target") || p.startsWith("apps/web"))).toBe(false);
  });
  test("a git crate's pinned source counts when it has no checksum", () => {
    const lock = `[[package]]\nname="g"\nversion="0.1.0"\nsource="git+https://x/y?rev=1#abc"\n`;
    expect(lockEntries(lock, ["g 0.1.0"])).toEqual(["g 0.1.0 git+https://x/y?rev=1#abc"]);
  });
  test("Windows manifest paths still give repo-relative forward-slash directories", () => {
    const w = { ...meta, workspace_root: "C:\\r", packages: meta.packages.map((p) => ({ ...p, manifest_path: p.manifest_path.replace("/r/", "C:\\r\\").replace(/\//g, "\\") })) };
    expect(graphFromMetadata(w as any).dirs).toEqual(["crates/lib"]);
  });
  test("the build config covers profiles, shared dependencies and the toolchain pins, not the workspace version", () => {
    const c = JSON.parse(buildConfig(root));
    expect(c.profile["web-release"]).toBeDefined();
    expect(Object.keys(c.deps).length).toBeGreaterThan(0);
    expect(c.rust).toBeTruthy();
    expect(Object.keys(c.task).some((k) => k.includes("wasm-bindgen"))).toBe(true);
    expect(Object.keys(c.task).some((k) => k.includes("binaryen"))).toBe(true);
    expect(JSON.stringify(c)).not.toContain('"version":"' + (Bun.TOML.parse(readFileSync(join(root, "Cargo.toml"), "utf8")) as any).workspace.package.version + '","');
  });
  test("the committed stamp is current (run scripts/web-input-stamp.ts to refresh)", async () => {
    const have = Bun.file(join(root, STAMP));
    expect(have.size).toBeGreaterThan(0);
    expect(await have.text()).toBe(`${stamp(root)}\n`);
  }, COLD);
});
