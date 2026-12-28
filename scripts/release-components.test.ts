// Covers the independent releases: the desktop app and each official plugin are
// separate release-please components (release-please-config.json, the
// manifest), release-please's own tags start only the components that released,
// release-client-plugin.yml builds and publishes one plugin, and
// release:version-check accepts each component's tag.
import { describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { bridgeInputs } from "./mobile-bridge-stamp";
import { inputDirs } from "./server-input-stamp";

const root = join(import.meta.dir, "..");
const read = (p: string) => readFileSync(join(root, p), "utf8");
const config = JSON.parse(read("release-please-config.json"));
const manifest = JSON.parse(read(".release-please-manifest.json"));
const pluginsLock = Bun.TOML.parse(read("plugins/client/Cargo.lock")) as any;
const workflow = (name: string) => read(join(".github/workflows", name));

// Every official plugin: a directory under plugins/client/ with a plugin.toml.
// Nothing else lists them, so a new plugin is picked up (and checked) here.
const PLUGINS = readdirSync(join(root, "plugins/client"), { withFileTypes: true })
  .filter((d) => d.isDirectory() && existsSync(join(root, "plugins/client", d.name, "plugin.toml")))
  .map((d) => d.name)
  .sort();

// The native apps are independent release-please components too.
const MOBILE_APPS = ["apps/ios", "apps/android"];
// The server is one too: a new package (absent from the manifest until its first release, 0.0.1).
const SERVER_APP = "apps/server";
// So is the browser app (apps/web): tag web-vX.Y.Z, never the latest release.
// It has been released, so it is in the manifest like the desktop app.
const WEB_APP = "apps/web";
// New packages: absent from the manifest until their first release, which starts at `initial-version`.
const NEW_PACKAGES = [...MOBILE_APPS, SERVER_APP];

// The bridge inputs, derived by the stamp script (mobile-bridge-stamp.test.ts).
const { crates: BRIDGE_CRATES, files: BRIDGE_FILES } = await bridgeInputs(root);

// The keys release-please's config schema allows
// (googleapis/release-please schemas/config.json, ReleaserConfigOptions and
// the top level), plus `component` and `package-name`, which the manifest
// releaser reads per package but the schema does not list.
const PACKAGE_KEYS = new Set([
  "always-update",
  "bump-minor-pre-major",
  "bump-patch-for-minor-pre-major",
  "changelog-host",
  "changelog-path",
  "changelog-sections",
  "changelog-type",
  "component",
  "component-no-space",
  "date-format",
  "draft",
  "draft-pull-request",
  "exclude-paths",
  "extra-files",
  "extra-label",
  "force-tag-creation",
  "include-commit-authors",
  "include-component-in-tag",
  "include-v-in-release-name",
  "include-v-in-tag",
  "initial-version",
  "make-latest",
  "package-name",
  "prerelease",
  "prerelease-type",
  "pull-request-footer",
  "pull-request-header",
  "pull-request-title-pattern",
  "release-as",
  "release-type",
  "separate-pull-requests",
  "skip-changelog",
  "skip-github-release",
  "skip-snapshot",
  "snapshot-label",
  "tag-separator",
  "version-file",
  "versioning",
]);
const TOP_KEYS = new Set([
  ...PACKAGE_KEYS,
  "$schema",
  "packages",
  "bootstrap-sha",
  "last-release-sha",
  "always-link-local",
  "plugins",
  "label",
  "release-label",
  "sequential-calls",
  "release-search-depth",
  "commit-search-depth",
  "group-pull-request-title-pattern",
]);

const tomlVersion = (path: string): string => (Bun.TOML.parse(read(path)) as any).version;
const crateVersion = (path: string): unknown => (Bun.TOML.parse(read(path)) as any).package.version;

describe("release-please components", () => {
  test("every key is one release-please knows", () => {
    for (const k of Object.keys(config)) expect(TOP_KEYS.has(k), k).toBe(true);
    for (const [path, pkg] of Object.entries<any>(config.packages)) {
      for (const k of Object.keys(pkg)) expect(PACKAGE_KEYS.has(k), `${path}: ${k}`).toBe(true);
    }
  });

  test("one Release PR per component: the desktop app, every plugin, both mobile apps, the server and the web app", () => {
    expect(PLUGINS.length).toBeGreaterThan(0);
    expect(config["separate-pull-requests"]).toBe(true);
    const expected = [".", ...NEW_PACKAGES, WEB_APP, ...PLUGINS.map((id) => `plugins/client/${id}`)].sort();
    expect(Object.keys(config.packages).sort()).toEqual(expected);
    // Every released component is in the manifest. A new package is absent until its
    // first Release PR adds it (it starts at `initial-version` with no compare link to
    // a release that never existed), so it may be present or not, never anything else.
    const released = Object.keys(manifest).sort();
    expect(released.filter((p) => !NEW_PACKAGES.includes(p))).toEqual(expected.filter((p) => !NEW_PACKAGES.includes(p)));
    for (const p of released) expect(expected, p).toContain(p);
    for (const id of PLUGINS) expect(config.packages[`plugins/client/${id}`].component).toBe(`client-plugin-${id}`);
  });

  for (const path of MOBILE_APPS) {
    const id = path.split("/")[1];
    describe(`${id} app`, () => {
      const pkg = config.packages[path];

      test("is an independent component with its own tag and changelog", () => {
        expect(pkg.component).toBe(id);
        expect(pkg["package-name"]).toBe(`${id}-app`);
        expect(pkg["include-component-in-tag"]).toBe(true);
        expect(pkg["changelog-path"]).toBe("CHANGELOG.md");
        expect(pkg["make-latest"]).toBe(false);
      });

      test("is a new package: first release is 0.0.1, in the manifest only once released", () => {
        if (manifest[path] !== undefined) {
          expect(manifest[path]).toMatch(/^\d+\.\d+\.\d+$/);
          expect(manifest[path]).toBe(read(join(path, "version.txt")).trim());
        }
        expect(pkg["initial-version"]).toBe("0.0.1");
      });

      test("version file, manifest and changelog agree", () => {
        const version = read(`${path}/version.txt`).trim();
        expect(version).toMatch(/^\d+\.\d+\.\d+$/);
        expect(existsSync(join(root, path, "CHANGELOG.md"))).toBe(true);
      });
    });
  }

  test("release.yml starts no workflow itself: the app token's tags do", () => {
    const rp = Bun.YAML.parse(workflow("release.yml")) as any;
    expect(rp.jobs.dispatch).toBeUndefined();
    expect(workflow("release.yml")).not.toContain("gh workflow run");
    expect(rp.jobs["release-please"].outputs).toBeUndefined();
    const ids = rp.jobs["release-please"].steps.map((s: any) => s.id);
    expect(ids).toEqual(["app", "rp"]);
  });

  test("the app workflows and release tags are independent", () => {
    expect(workflow("ios.yml")).toContain('"apps/ios/**"');
    expect(workflow("ios.yml")).not.toContain('"apps/android/**"');
    expect(workflow("android.yml")).toContain('"apps/android/**"');
    expect(workflow("android.yml")).not.toContain('"apps/ios/**"');
    expect(workflow("ios-release.yml")).toContain('tags: ["ios-v*", "!ios-v*-beta.*"]');
    expect(workflow("android-release.yml")).toContain('tags: ["android-v*"]');
    expect(existsSync(join(root, ".github/workflows/mobile.yml"))).toBe(false);
    expect(existsSync(join(root, ".github/workflows/mobile-release.yml"))).toBe(false);
  });

  test("the desktop app is component `desktop`, tags desktop-vX.Y.Z and ignores plugin commits", () => {
    const app = config.packages["."];
    expect(app.component).toBe("desktop");
    expect(app["include-component-in-tag"]).toBe(true);
    // The full list (every directory with no desktop input) is checked in release-please.test.ts.
    for (const p of ["plugins", "apps/ios", "apps/android", "crates/mobile", "mise-tasks/mobile", "apps/server", "crates/server", "docs", "mise-tasks/server", "mise-tasks/web", "apps/web"]) {
      expect(app["exclude-paths"], p).toContain(p);
    }
    // release-please matches exclude-paths as directory prefixes, so a single
    // file entry would do nothing.
    for (const p of app["exclude-paths"]) expect(statSync(join(root, p)).isDirectory(), p).toBe(true);
    expect(app["changelog-path"]).toBe("CHANGELOG.md");
  });

  test("no last-release-sha: each component finds its previous release by tag", () => {
    // desktop-v0.0.7 and client-plugin-<id>-v0.1.0 tag the v0.0.7 commit, so a
    // pinned sha would only cap how far back release-please looks.
    expect(config["last-release-sha"]).toBeUndefined();
    for (const pkg of Object.values<any>(config.packages)) expect(pkg["last-release-sha"]).toBeUndefined();
  });

  for (const id of PLUGINS) {
    describe(`plugin ${id}`, () => {
      const path = `plugins/client/${id}`;
      const pkg = config.packages[path];

      test("is component client-plugin-<id>, tagged client-plugin-<id>-vX.Y.Z, never the latest release", () => {
        expect(pkg.component).toBe(`client-plugin-${id}`);
        expect(pkg["package-name"]).toBe(`client-plugin-${id}`);
        expect(pkg["include-component-in-tag"]).toBe(true);
        expect(config["include-v-in-tag"]).toBe(true);
        expect(pkg["tag-separator"] ?? config["tag-separator"] ?? "-").toBe("-");
        expect(pkg["release-type"] ?? config["release-type"]).toBe("simple");
        expect(pkg["make-latest"]).toBe(false);
        expect(pkg["exclude-paths"]).toBeUndefined();
      });

      test("keeps its own changelog in the plugin directory", () => {
        expect(pkg["changelog-path"]).toBe("CHANGELOG.md");
      });

      test("bumps its crate, its plugin.toml and its plugins/client/Cargo.lock entry", () => {
        expect(pkg["extra-files"]).toEqual([
          { type: "toml", path: "Cargo.toml", jsonpath: "$.package.version" },
          { type: "toml", path: "plugin.toml", jsonpath: "$.version" },
          {
            type: "toml",
            path: "/plugins/client/Cargo.lock",
            // release-please parses TOML into tagged values: `.value` holds the string.
            jsonpath: `$.package[?(@.name.value == '${id}')].version`,
          },
        ]);
      });

      test("manifest, crate, plugin.toml and lock agree, off the workspace version", () => {
        const v = manifest[path];
        expect(v).toMatch(/^\d+\.\d+\.\d+$/);
        expect(crateVersion(`${path}/Cargo.toml`)).toBe(v);
        expect(tomlVersion(`${path}/plugin.toml`)).toBe(v);
        const entries = pluginsLock.package.filter((p: any) => p.name === id && !p.source);
        expect(entries.length).toBe(1);
        expect(entries[0].version).toBe(v);
        expect((Bun.TOML.parse(read(`${path}/plugin.toml`)) as any).id).toBe(id);
      });
    });
  }
});

describe("release.yml", () => {
  const release = workflow("release.yml");

  test("release-please runs with the CI app token, so its tags start the release workflows", () => {
    const rp = Bun.YAML.parse(release) as any;
    const job = rp.jobs["release-please"];
    expect(job.if).toBe("github.repository == 'oscarbc96/parla'");
    expect(release).toContain('CONTRIBUTING.md "Releases"');
    expect(release).not.toContain("Release automation");
    expect(job.permissions).toEqual({});
    const [mint, action] = job.steps;
    expect(mint.id).toBe("app");
    expect(mint.uses).toContain("actions/create-github-app-token@");
    expect(mint.with["permission-contents"]).toBe("write");
    expect(mint.with["permission-pull-requests"]).toBe("write");
    expect(Object.keys(mint.with).filter((k) => k.startsWith("permission-")).sort()).toEqual([
      "permission-contents",
      "permission-pull-requests",
    ]);
    expect(action.uses).toContain("googleapis/release-please-action@");
    expect(action.with.token).toBe("${{ steps.app.outputs.token }}");
    expect(release).not.toContain("github.token");
  });

  test("each release workflow starts on its component's tag, as release-please names it", () => {
    const tags: Record<string, string> = {
      "release-build.yml": "desktop-v*",
      "release-client-plugin.yml": "client-plugin-*-v*",
      "release-server.yml": "server-v*",
      "release-web.yml": "web-v*",
      "ios-release.yml": "ios-v*",
      "android-release.yml": "android-v*",
    };
    for (const [file, tag] of Object.entries(tags)) {
      const wf = Bun.YAML.parse(workflow(file)) as any;
      // The iOS release refuses its own beta tags (its betas are TestFlight only);
      // android-release.yml builds the Android betas.
      const mobile = file === "ios-release.yml";
      expect(wf.on.push.tags, file).toEqual(mobile ? [tag, `!${tag.replace("*", "*-beta.*")}`] : [tag]);
      expect(wf.on.push.branches, file).toBeUndefined();
      expect(wf.on, file).toHaveProperty("workflow_dispatch");
    }
    // Every released component's tag matches one of those patterns.
    const patterns = Object.values(tags).map((t) => new RegExp("^" + t.replace(/\*/g, ".*") + "$"));
    for (const pkg of Object.values<any>(config.packages)) {
      const tag = `${pkg.component}-v1.2.3`;
      expect(
        patterns.some((r) => r.test(tag)),
        tag,
      ).toBe(true);
    }
  });

  test("no workflow or mise task names a plugin", () => {
    const files = readdirSync(join(root, ".github/workflows")).map((f) => `.github/workflows/${f}`);
    for (const f of [...files, "mise.toml"]) {
      for (const id of PLUGINS) expect(read(f), `${f}: ${id}`).not.toContain(`plugins/client/${id}`);
      expect(read(f), f).not.toMatch(/\bplugin_[a-z]+_(release_created|tag_name)\b/);
    }
  });
});

describe("release-client-plugin.yml", () => {
  const wf = workflow("release-client-plugin.yml");
  const job = (name: string) => {
    const start = wf.indexOf(`\n  ${name}:\n`);
    expect(start, name).toBeGreaterThan(-1);
    const rest = wf.slice(start + 1);
    const next = rest.slice(1).search(/\n {2}[a-z-]+:\n/);
    return next === -1 ? rest : rest.slice(0, next + 1);
  };

  test("publish fails first thing when the plugin index secret key is empty", () => {
    const steps = (Bun.YAML.parse(wf) as any).jobs.publish.steps as any[];
    const guard = steps.findIndex((s) => s.name === "Require the plugin index key");
    // Right after checkout, before any tool install or download.
    expect(guard).toBe(1);
    const step = steps[guard];
    expect(step.env.PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY).toBe("${{ secrets.PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY }}");
    const dir = mkdtempSync(join(tmpdir(), "key-guard-"));
    const out = join(dir, "out");
    // A fake gh records what a beta without the key deletes; the real one is never reached.
    writeFileSync(join(dir, "gh"), `#!/bin/sh\necho "gh $*" >> "${dir}/gh.log"\n`, { mode: 0o755 });
    const run = (env: Record<string, string>) =>
      Bun.spawnSync(["bash", "-c", step.run], { env: { PATH: `${dir}:${process.env.PATH ?? ""}`, GITHUB_OUTPUT: out, ...env } });
    const empty = run({ TAG: "client-plugin-giphy-v0.2.0" });
    expect(empty.exitCode).not.toBe(0);
    const set = run({ TAG: "client-plugin-giphy-v0.2.0", PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY: "secret" });
    expect(set.exitCode).toBe(0);
    expect(set.stdout.toString() + set.stderr.toString()).not.toContain("secret");
    expect(readFileSync(out, "utf8")).toBe("ready=true\n");
    expect(existsSync(join(dir, "gh.log"))).toBe(false);
    // A beta without the key drops its draft and tag and ends with a notice, not a failure.
    writeFileSync(out, "");
    const beta = run({ TAG: "client-plugin-giphy-v0.2.0-beta.1", GITHUB_REPOSITORY: "o/r" });
    expect(beta.exitCode).toBe(0);
    expect(beta.stdout.toString()).toContain("::notice::");
    expect(readFileSync(out, "utf8")).toBe("ready=false\n");
    expect(readFileSync(join(dir, "gh.log"), "utf8")).toContain("release delete client-plugin-giphy-v0.2.0-beta.1 --cleanup-tag --yes");
  });

  test("runs on its tag or a dispatch, derives the plugin id and version from a client-plugin tag", () => {
    expect(wf).toMatch(/\non:\n {2}workflow_dispatch:\n {2}push:\n {4}tags: \["client-plugin-\*-v\*"\]/);
    expect(wf).toContain("refs/tags/client-plugin-");
    expect(wf).toContain("mise run release:version-check");
  });

  test("builds, tests and packs only that plugin", () => {
    const build = job("build");
    expect(build).toContain("runs-on: ubuntu-latest");
    expect(build).toContain("mise run client-plugins:test");
    expect(build).toContain("mise run client-plugins:package");
    expect(build).toContain("PARLA_CLIENT_PLUGIN: ${{ steps.vars.outputs.id }}");
  });

  test("publishes from the plugin's own environment, signed, attested and never latest", () => {
    const publish = job("publish");
    expect(publish).toContain("environment: release-client-plugin-${{ needs.build.outputs.id }}");
    expect(publish).toContain("secrets.PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY");
    expect(publish).toContain("minisign");
    expect(publish).toContain("actions/attest@");
    expect(publish).toContain("--latest=false");
    expect(publish).not.toContain("--latest ");
    expect(publish).toContain("CHANGELOG.md");
    expect(publish).not.toContain("TODO");
    expect(publish).toContain("if: startsWith(github.ref, 'refs/tags/client-plugin-')");
  });

  test("updates the signed index in its own serialized job after publish", () => {
    const update = job("update-index");
    expect(update).toMatch(/needs: \[build, publish\]/);
    expect(update).toContain("if: startsWith(github.ref, 'refs/tags/client-plugin-')");
    expect(update).toContain("environment: release-client-plugin-${{ needs.build.outputs.id }}");
    expect(update).toMatch(/concurrency:\n {6}group: client-plugins-index\n {6}cancel-in-progress: false\n/);
    expect(update).toMatch(/permissions:\n {6}contents: write\n {4}[a-z]/);
    expect(update).toContain("PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY: ${{ secrets.PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY }}");
    expect(update).toContain("PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: ${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
    expect(update).toContain('mise run release:client-plugin-index -- "$TAG"');
    expect(update).toContain("umask 077");
    expect(update).toMatch(/keyfile=\$\(mktemp /);
    expect(update).toContain(`trap 'rm -f "\${keyfile:?}"' EXIT`);
    expect(update).toContain("env -u PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY");
    // The key is never printed: no echo, no xtrace, no key in a command line.
    for (const line of update.split("\n")) {
      if (line.includes("PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY") && /\b(echo|cat)\b/.test(line)) {
        throw new Error(`echoes the key: ${line}`);
      }
    }
    expect(update).not.toContain("set -x");
    expect(update).not.toMatch(/--[a-z-]+[ =]"?\$\{?PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY/);
    // The plugin's publish job no longer touches the index.
    expect(job("publish")).not.toContain("client-plugins-index");
  });

  test("the index task runs the tested script", () => {
    expect(read("mise.toml")).toMatch(
      /\[tasks\."release:client-plugin-index"\]\n[^[]*run = "bun scripts\/client-plugin-index\.ts"/,
    );
  });

  test("never touches the desktop build or the desktop environment", () => {
    const code = wf
      .split("\n")
      .filter((l) => !l.trimStart().startsWith("#"))
      .join("\n");
    expect(code).not.toContain("release-build.yml");
    expect(code).not.toContain("environment: release-desktop\n");
    expect(code).not.toContain("PARLA_UPDATE_SECRET_KEY");
  });
});

describe("release:version-check per component", () => {
  // A throwaway tree with one plugin, and saved `cargo metadata` output, so
  // the cases need no cargo run.
  function tree(opts: { crate: string; manifest: string; lock: string; id?: string }) {
    const dir = mkdtempSync(join(tmpdir(), "version-check-plugin-"));
    mkdirSync(join(dir, "plugins", "client", "giphy"), { recursive: true });
    writeFileSync(
      join(dir, "plugins/client/giphy/plugin.toml"),
      `id = "${opts.id ?? "giphy"}"\nname = "GIF search: Giphy"\nversion = "${opts.manifest}"\napi = "0.2"\n\n[grants]\nversion = "9.9.9"\n`,
    );
    writeFileSync(
      join(dir, "plugins/client/Cargo.lock"),
      `version = 4\n\n[[package]]\nname = "giphy"\nversion = "${opts.lock}"\n\n[[package]]\nname = "klipy"\nversion = "7.7.7"\n`,
    );
    const meta = {
      workspace_members: ["path+file:///x/plugins/client/giphy#0.0.0", "path+file:///x/plugins/client/klipy#0.0.0"],
      packages: [
        { id: "path+file:///x/plugins/client/giphy#0.0.0", name: "giphy", version: opts.crate, manifest_path: "/x/plugins/client/giphy/Cargo.toml" },
        { id: "path+file:///x/plugins/client/klipy#0.0.0", name: "klipy", version: "7.7.7", manifest_path: "/x/plugins/client/klipy/Cargo.toml" },
      ],
    };
    const saved = join(dir, "metadata.json");
    writeFileSync(saved, JSON.stringify(meta));
    return (...args: string[]) => {
      const p = Bun.spawnSync(
        ["env", `PARLA_CARGO_METADATA_FILE=${saved}`, join(root, "mise-tasks/release/version-check"), ...args],
        { cwd: dir, stdout: "pipe", stderr: "pipe" },
      );
      return { code: p.exitCode, out: p.stdout.toString() + p.stderr.toString() };
    };
  }

  test("accepts client-plugin-<id>-v<version> when the crate, plugin.toml and lock agree", () => {
    const check = tree({ crate: "0.2.0", manifest: "0.2.0", lock: "0.2.0" });
    const ok = check("--", "client-plugin-giphy-v0.2.0");
    expect(ok.out).toContain("ok: client-plugin-giphy-v0.2.0");
    expect(ok.code).toBe(0);
  });

  test("rejects a version none of them has", () => {
    const check = tree({ crate: "0.2.0", manifest: "0.2.0", lock: "0.2.0" });
    expect(check("client-plugin-giphy-v0.3.0").code).not.toBe(0);
  });

  test("rejects a crate, plugin.toml or lock that disagrees", () => {
    for (const bad of [
      { crate: "0.1.0", manifest: "0.2.0", lock: "0.2.0" },
      { crate: "0.2.0", manifest: "0.1.0", lock: "0.2.0" },
      { crate: "0.2.0", manifest: "0.2.0", lock: "0.1.0" },
    ]) {
      const r = tree(bad)("client-plugin-giphy-v0.2.0");
      expect(r.code, JSON.stringify(bad)).not.toBe(0);
    }
  });

  test("rejects an unknown plugin, a manifest id that differs and a malformed tag", () => {
    const check = tree({ crate: "0.2.0", manifest: "0.2.0", lock: "0.2.0" });
    expect(check("client-plugin-nope-v0.2.0").code).not.toBe(0);
    expect(check("client-plugin-../giphy-v0.2.0").code).not.toBe(0);
    expect(check("client-plugin-giphy-0.2.0").code).not.toBe(0);
    const wrongId = tree({ crate: "0.2.0", manifest: "0.2.0", lock: "0.2.0", id: "klipy" });
    expect(wrongId("client-plugin-giphy-v0.2.0").code).not.toBe(0);
  });
});

describe("release:version-check desktop tag", () => {
  // Crates shared with other workspaces are unversioned (0.0.0) and must not count as disagreeing.
  const run = (versions: Record<string, string>, tag: string) => {
    const dir = mkdtempSync(join(tmpdir(), "version-check-desktop-"));
    const ids = Object.keys(versions).map((n) => `path+file:///x/${n}#${versions[n]}`);
    const meta = {
      workspace_members: ids,
      packages: Object.keys(versions).map((n, i) => ({ id: ids[i], name: n, version: versions[n], source: null })),
    };
    const saved = join(dir, "metadata.json");
    writeFileSync(saved, JSON.stringify(meta));
    const p = Bun.spawnSync(["env", `PARLA_CARGO_METADATA_FILE=${saved}`, join(root, "mise-tasks/release/version-check"), tag], {
      cwd: dir,
      stdout: "pipe",
      stderr: "pipe",
    });
    return { code: p.exitCode, out: p.stdout.toString() + p.stderr.toString() };
  };

  test("accepts a tag that matches the versioned members, ignoring 0.0.0 shared crates", () => {
    const r = run({ parla: "0.0.8", domain: "0.0.8", protocol: "0.0.0" }, "desktop-v0.0.8");
    expect(r.out).toContain("ok: desktop-v0.0.8");
    expect(r.code).toBe(0);
  });

  test("still rejects versioned members that disagree and a wrong tag", () => {
    expect(run({ parla: "0.0.8", domain: "0.0.7", protocol: "0.0.0" }, "desktop-v0.0.8").code).not.toBe(0);
    expect(run({ parla: "0.0.8", protocol: "0.0.0" }, "desktop-v0.0.9").code).not.toBe(0);
  });
});

function task(name: string, args: string[], env: Record<string, string> = {}, cwd = root) {
  const p = Bun.spawnSync([join(root, "mise-tasks/release", name), ...args], {
    cwd,
    env: { PATH: process.env.PATH ?? "", HOME: process.env.HOME ?? "", ...env },
    stdout: "pipe",
    stderr: "pipe",
  });
  return { code: p.exitCode, stdout: p.stdout.toString(), stderr: p.stderr.toString() };
}

describe("release:changelog-section", () => {
  const changelog = [
    "# Changelog",
    "",
    "## [0.2.0](https://github.com/o/r/compare/client-plugin-giphy-v0.1.1...client-plugin-giphy-v0.2.0) (2026-12-05)",
    "",
    "### Features",
    "",
    "* search stickers ([#9](https://github.com/o/r/issues/9))",
    "",
    "## 0.1.1 (2026-12-04)",
    "",
    "### Fixes",
    "",
    "* retry on 429",
    "",
  ].join("\n");
  const file = join(mkdtempSync(join(tmpdir(), "changelog-")), "CHANGELOG.md");
  writeFileSync(file, changelog);

  test("prints only that version's section, without its heading", () => {
    const r = task("changelog-section", ["--", file, "0.2.0"]);
    expect(r.code).toBe(0);
    expect(r.stdout).toContain("* search stickers");
    expect(r.stdout).not.toContain("retry on 429");
    expect(r.stdout).not.toMatch(/^## /m);
    const older = task("changelog-section", [file, "0.1.1"]);
    expect(older.stdout.trim()).toBe("### Fixes\n\n* retry on 429");
  });

  test("fails on a version with no section", () => {
    expect(task("changelog-section", [file, "0.2"]).code).not.toBe(0);
    expect(task("changelog-section", [file, "9.9.9"]).code).not.toBe(0);
  });
});

describe("release:client-plugin-sign", () => {
  const minisign = Bun.which("minisign");
  if (!minisign) throw new Error("minisign is not installed; run `mise install` first");
  const dir = mkdtempSync(join(tmpdir(), "client-plugin-sign-"));
  const pub = join(dir, "key.pub");
  const key = join(dir, "key.sec");
  expect(Bun.spawnSync([minisign, "-G", "-E", "-W", "-p", pub, "-s", key, "-f"]).exitCode).toBe(0);
  const pubKey = readFileSync(pub, "utf8").trim().split("\n").pop()!;
  const pkg = join(dir, "giphy-0.2.0.parlaclientplugin");
  writeFileSync(pkg, "package bytes");

  test("signs the package with a trusted comment naming the plugin, version and file", () => {
    const r = task("client-plugin-sign", ["--", pkg, "giphy", "0.2.0"], {
      PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY: readFileSync(key, "utf8"),
      PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: pubKey,
    });
    expect(r.stderr).toBe("");
    expect(r.code).toBe(0);
    const v = Bun.spawnSync([minisign, "-V", "-P", pubKey, "-m", pkg, "-x", `${pkg}.minisig`]);
    expect(v.exitCode).toBe(0);
    expect(v.stdout.toString()).toContain("Trusted comment: parla-client-plugin giphy 0.2.0 giphy-0.2.0.parlaclientplugin");
  });

  test("refuses to publish unsigned: no secret key is an error", () => {
    const r = task("client-plugin-sign", [pkg, "giphy", "0.2.0"]);
    expect(r.code).not.toBe(0);
    expect(r.stderr).toContain("PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY");
  });

  test("a public key that does not match the secret fails and leaves no signature", () => {
    const other = join(dir, "other");
    Bun.spawnSync([minisign, "-G", "-E", "-W", "-p", `${other}.pub`, "-s", `${other}.sec`, "-f"]);
    const otherPub = readFileSync(`${other}.pub`, "utf8").trim().split("\n").pop()!;
    const fresh = join(dir, "klipy-0.2.0.parlaclientplugin");
    writeFileSync(fresh, "x");
    const r = task("client-plugin-sign", [fresh, "klipy", "0.2.0"], {
      PARLA_CLIENT_PLUGIN_INDEX_SECRET_KEY: readFileSync(key, "utf8"),
      PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: otherPub,
    });
    expect(r.code).not.toBe(0);
    expect(Bun.file(`${fresh}.minisig`).size).toBe(0);
  });
});

describe("mobile pipeline", () => {
  const wf = (name: string) => Bun.YAML.parse(workflow(name)) as any;
  const triggerPaths = (name: string) => {
    const on = wf(name).on;
    return [on.pull_request.paths, on.push.paths] as string[][];
  };

  test("the bridge's include_str! inputs are found", () => {
    expect(BRIDGE_CRATES).toEqual([
      "crates/core/call_crypto",
      "crates/core/domain",
      "crates/core/effects",
      "crates/core/i18n",
      "crates/core/protocol",
      "crates/core/redact",
      "crates/core/settings",
      "crates/core/sign_in",
      "crates/core/store",
      "crates/core/theme_file",
      "crates/desktop/web_view",
      "crates/mobile/ffi",
      "crates/providers/native/call_member",
      "crates/providers/native/provider",
      "crates/providers/slack/api",
      "crates/providers/slack/auth",
      "crates/providers/slack/markup",
      "crates/providers/slack/provider",
      "crates/providers/slack/realtime",
      "crates/providers/slack/redact",
    ]);
    expect(BRIDGE_FILES).toContain("assets/settings/default.json");
    expect(BRIDGE_FILES).toContain("assets/settings/initial_user_settings.jsonc");
    expect(BRIDGE_FILES).toContain("i18n/locales.toml");
  });

  for (const name of ["ios.yml", "android.yml", "mobile-bindings.yml"]) {
    test(`${name} runs when a bridge crate or compiled-in file changes`, () => {
      for (const list of triggerPaths(name)) {
        for (const c of BRIDGE_CRATES) expect(list, `${name}: ${c}`).toContain(`${c}/**`);
        for (const f of BRIDGE_FILES) expect(list, `${name}: ${f}`).toContain(f);
      }
    });
  }

  test("mobile-bindings.yml lints the bridge with clippy, warnings denied", () => {
    const runs = wf("mobile-bindings.yml").jobs.bindings.steps.map((s: any) => s.run ?? "");
    expect(runs.some((r: string) => r.includes("mobile:clippy"))).toBe(true);
    const task = read("mise-tasks/mobile/clippy");
    expect(task).toContain("cargo clippy -p ffi --all-targets --all-features --locked -- -D warnings");
  });

  const stores = [
    { file: "ios-release.yml", job: "ios-store", env: "release-ios", prefix: "ios-v" },
    { file: "android-release.yml", job: "android-store", env: "release-android", prefix: "android-v" },
  ];
  for (const { file, job, env, prefix } of stores) {
    describe(file, () => {
      const w = wf(file);

      test(`${job} runs only on a ${prefix}* tag with store set, never from a branch`, () => {
        const j = w.jobs[job];
        expect(j.environment).toBe(env);
        expect(j.if).toBe(`inputs.store && startsWith(github.ref, 'refs/tags/${prefix}')`);
      });

      test(`${job} checks out the ref that passed the environment rule, not inputs.tag`, () => {
        const checkout = w.jobs[job].steps.find((s: any) => (s.uses ?? "").startsWith("actions/checkout"));
        expect(checkout.with.ref).toBe("${{ github.ref }}");
      });

      test("publish un-drafts the release without making it latest", () => {
        const run = w.jobs.publish.steps.map((s: any) => s.run ?? "").join("\n");
        expect(run).toContain('gh release edit "$TAG" --draft=false --latest=false');
        expect(w.jobs.publish.permissions.contents).toBe("write");
      });
    });
  }

  test("iOS uploads its assets before un-drafting", () => {
    const run = wf("ios-release.yml").jobs.publish.steps.map((s: any) => s.run ?? "").join("\n");
    expect(run.indexOf("gh release upload")).toBeGreaterThanOrEqual(0);
    expect(run.indexOf("gh release upload")).toBeLessThan(run.indexOf("gh release edit"));
  });

  test("Android never attaches unsigned APK/AAB to a release: only a beta's signed APK is", () => {
    const w = wf("android-release.yml");
    const upload = (job: string) => w.jobs[job].steps.filter((s: any) => (s.uses ?? "").startsWith("actions/upload-artifact"));
    expect(upload("android")).toEqual([]);
    expect(upload("android-beta").map((s: any) => s.with.path)).toEqual(["apps/android/app/build/outputs/apk/release/app-release.apk"]);
    for (const st of w.jobs.publish.steps) {
      const touches = /gh release upload|download-artifact/.test(`${st.run ?? ""} ${st.uses ?? ""}`);
      // Only the beta steps, which need the signed build's success, upload or download.
      if (touches) expect(st.if, st.name).toContain("needs.android-beta.result == 'success'");
    }
  });
});

describe("web release", () => {
  const web = config.packages[WEB_APP];
  test("is component `web`, tagged web-vX.Y.Z, never the latest release", () => {
    expect(web.component).toBe("web");
    expect(web["package-name"]).toBe("parla-web");
    expect(web["include-component-in-tag"]).toBe(true);
    expect(web["make-latest"]).toBe(false);
    expect(web["changelog-path"]).toBe("CHANGELOG.md");
    expect(web["initial-version"]).toBe("0.0.1");
    expect(web["version-file"]).toBe("version.txt");
    expect(existsSync(join(root, WEB_APP, "CHANGELOG.md"))).toBe(true);
    expect(read(join(WEB_APP, "version.txt")).trim()).toBe(manifest[WEB_APP]);
  });
  test("release-web.yml starts on the web app's own tag, not from release.yml", () => {
    const wf = workflow("release-web.yml");
    expect(wf).toContain('tags: ["web-v*"]');
    expect(workflow("release.yml")).not.toContain("web_tag");
  });
  test("has no additional-paths: a stamp file under the package carries the inputs, written on main by the stamps workflow", () => {
    expect(web["additional-paths"]).toBeUndefined();
    expect(existsSync(join(root, WEB_APP, "inputs.sha256"))).toBe(true);
    const tasks = (Bun.TOML.parse(read("mise.toml")) as any).tasks;
    expect(tasks["web:stamp"].run).toBe("bun scripts/web-input-stamp.ts");
    expect(tasks["web:stamp-check"]).toBeUndefined();
    expect(tasks["web:release"]).toBeUndefined(); // a file task: mise-tasks/web/release
  });
  test("release-web.yml builds on PRs without secrets and publishes only from web-v tags in release-web", () => {
    const text = workflow("release-web.yml");
    const wf = Bun.YAML.parse(text) as any;
    expect(wf.permissions).toEqual({});
    expect(Object.keys(wf.on).sort()).toEqual(["pull_request", "push", "workflow_dispatch"]);
    // Only the release files: ci.yml's web-build already builds the wasm on every crate PR.
    expect(wf.on.pull_request.paths).toEqual([
      ".github/workflows/release-web.yml",
      ".github/workflows/web-dist.yml",
      ".github/actions/setup/**",
      "mise-tasks/web/release",
      "scripts/web/merge-sbom.ts",
      "mise-tasks/release/version-check",
      "mise-tasks/release/sums",
      "apps/web/version.txt",
      "apps/web/CHANGELOG.md",
    ]);
    // The tag check, then the build in web-dist.yml (shared with release-server.yml): no secrets, no environment.
    const check = wf.jobs.check;
    expect(check.permissions).toEqual({ contents: "read" });
    expect(check.steps.find((s: any) => s.run?.includes("release:version-check")).run).toContain('mise run release:version-check -- "$TAG"');
    expect(check.steps.find((s: any) => s.run?.includes("release:version-check")).if).toBe("startsWith(github.ref, 'refs/tags/web-v')");
    const build = wf.jobs.build;
    expect(build.needs).toBe("check");
    expect(build.uses).toBe("./.github/workflows/web-dist.yml");
    expect(build.with).toEqual({ artifact: "release-web" });
    expect(build.permissions).toEqual({ contents: "read" });
    expect(build.environment).toBeUndefined();
    const dist = Bun.YAML.parse(workflow("web-dist.yml")) as any;
    const runs = dist.jobs.build.steps.map((s: any) => s.run ?? "").join("\n");
    expect(runs).toContain("mise run web:build");
    expect(runs).toContain("mise run web:release");
    expect(JSON.stringify(build)).not.toContain("secrets.");
    expect(JSON.stringify(dist)).not.toContain("gh release");
    const publish = wf.jobs.publish;
    expect(publish.needs).toBe("build");
    expect(publish.if).toBe("startsWith(github.ref, 'refs/tags/web-v')");
    expect(publish.environment).toBe("release-web");
    expect(publish.permissions).toEqual({ contents: "write", "id-token": "write", attestations: "write" });
    expect(text).toContain("mise run release:sums -- ");
    expect(text).toContain("actions/attest@");
    expect(text).toContain("actions/attest-sbom@");
    expect(text).toContain('gh release upload "$TAG"');
    expect(text).toContain("--clobber");
    expect(text).toContain('gh release edit "$TAG" --draft=false --latest=false');
    // Pinned by SHA, no credentials left in the checkout, no expression inside a run script.
    for (const w of [wf, dist]) {
      for (const job of Object.values<any>(w.jobs)) {
        for (const st of job.steps ?? []) {
          if (st.uses && !st.uses.startsWith("./")) expect(st.uses, st.uses).toMatch(/@[0-9a-f]{40}$/);
          if (st.uses?.startsWith("actions/checkout")) expect(st.with["persist-credentials"]).toBe(false);
          if (st.run) expect(st.run, st.run).not.toContain("${{");
        }
      }
    }
  });
  test("the release-web.yml actions are the same pinned versions release-server.yml uses", () => {
    const pins = (t: string) => new Set(t.match(/uses: \S+@[0-9a-f]{40} # \S+/g));
    const server = pins(workflow("release-server.yml"));
    for (const f of ["release-web.yml", "web-dist.yml"]) for (const u of pins(workflow(f))) expect(server.has(u) || pins(workflow("web-dist.yml")).has(u), u).toBe(true);
  });
  test("version-check accepts web-v<version> only against apps/web/version.txt", () => {
    const dir = mkdtempSync(join(tmpdir(), "version-check-web-"));
    mkdirSync(join(dir, "apps/web"), { recursive: true });
    const run = (file: string, tag: string) => {
      writeFileSync(join(dir, "apps/web/version.txt"), file);
      const p = Bun.spawnSync([join(root, "mise-tasks/release/version-check"), "--", tag], { cwd: dir, stdout: "pipe", stderr: "pipe" });
      return { code: p.exitCode, out: p.stdout.toString() + p.stderr.toString() };
    };
    expect(run("1.2.3\n", "web-v1.2.3").code).toBe(0);
    expect(run("1.2.3\n", "web-v1.2.4").code).toBe(1);
    expect(run("1.2.3\n", "web-1.2.3").code).not.toBe(0);
    expect(run("", "web-v1.2.3").code).toBe(1);
  });
  test("web:release's SBOM covers the app and the call module, merged into the one file the attestations and the server archive use", () => {
    const sh = read("mise-tasks/web/release");
    expect(sh).toContain("--manifest-path apps/web/Cargo.toml");
    expect(sh).toContain("--manifest-path apps/web/call/Cargo.toml");
    expect(sh).toContain("bun scripts/web/merge-sbom.ts");
    // Unchanged names: the workflows and the server release read this one file.
    expect(sh).toContain('"$out/$base.cdx.json"');
    expect(workflow("release-web.yml")).toContain("parla-web-${{ env.VERSION }}.cdx.json");
    expect(workflow("web-dist.yml")).toContain("parla-web-*.cdx.json");
  });
  test("web:release packs apps/web/dist reproducibly: sorted, fixed mtime, owner 0, only the dist and the licence", () => {
    const dir = mkdtempSync(join(tmpdir(), "release-web-"));
    const dist = join(dir, "dist");
    mkdirSync(join(dist, "assets"), { recursive: true });
    writeFileSync(join(dist, "index.html"), "<html></html>");
    writeFileSync(join(dist, "version.txt"), "1.2.3\n");
    writeFileSync(join(dist, "assets/b.js"), "b");
    writeFileSync(join(dist, "assets/a.wasm"), "a");
    // The call module (apps/web/call) is part of the dist, in a folder of its own.
    mkdirSync(join(dist, "call/assets"), { recursive: true });
    mkdirSync(join(dist, "call/root"), { recursive: true });
    writeFileSync(join(dist, "call/index.html"), "<html></html>");
    writeFileSync(join(dist, "call/assets/c.wasm"), "c");
    writeFileSync(join(dist, "call/root/mic_encoder_worklet.js"), "m");
    // The upstream checkout the call module is built from ships the licences of its worker and worklet files.
    const upstream = join(dir, "upstream");
    mkdirSync(join(upstream, "neteq"), { recursive: true });
    writeFileSync(join(upstream, "LICENSE-APACHE"), "apache text\n");
    writeFileSync(join(upstream, "LICENSE-MIT"), "mit text\n");
    writeFileSync(join(upstream, "neteq/LICENSE-WEBRTC"), "webrtc text\n");
    const pack = (out: string, up: string = upstream) => {
      const p = Bun.spawnSync(["sh", join(root, "mise-tasks/web/release")], {
        cwd: root,
        env: { ...process.env, PARLA_WEB_DIST: dist, PARLA_WEB_RELEASE_OUT: out, PARLA_WEB_RELEASE_VERSION: "1.2.3", PARLA_WEB_SKIP_SBOM: "1", PARLA_WEB_CALL_UPSTREAM_DIR: up },
        stdout: "pipe",
        stderr: "pipe",
      });
      return { code: p.exitCode, out: p.stdout.toString() + p.stderr.toString() };
    };
    const a = join(dir, "out-a");
    const b = join(dir, "out-b");
    expect(pack(a).code).toBe(0);
    // Later mtimes on the sources must not change the archive.
    Bun.spawnSync(["touch", "-t", "203001010000", join(dist, "index.html")]);
    expect(pack(b).code).toBe(0);
    const tgz = "parla-web-1.2.3.tar.gz";
    expect(new Bun.CryptoHasher("sha256").update(readFileSync(join(a, tgz))).digest("hex")).toBe(
      new Bun.CryptoHasher("sha256").update(readFileSync(join(b, tgz))).digest("hex"),
    );
    const list = Bun.spawnSync(["tar", "-tzf", join(a, tgz)]).stdout.toString().split("\n").filter(Boolean).filter((n) => !n.endsWith("/"));
    expect(list).toEqual([
      "parla-web-1.2.3/LICENSE",
      "parla-web-1.2.3/LICENSE-neteq-WebRTC",
      "parla-web-1.2.3/LICENSE-videocall-rs-Apache-2.0",
      "parla-web-1.2.3/LICENSE-videocall-rs-MIT",
      "parla-web-1.2.3/assets/a.wasm",
      "parla-web-1.2.3/assets/b.js",
      "parla-web-1.2.3/call/assets/c.wasm",
      "parla-web-1.2.3/call/index.html",
      "parla-web-1.2.3/call/root/mic_encoder_worklet.js",
      "parla-web-1.2.3/index.html",
      "parla-web-1.2.3/version.txt",
    ]);
    const verbose = Bun.spawnSync(["tar", "-tvzf", join(a, tgz)]).stdout.toString();
    expect(verbose).toMatch(/1980/);
    expect(verbose).toMatch(/-rw-r--r--/);
    expect(verbose).toMatch(/drwxr-xr-x/);
    // The licence texts are the upstream's own bytes.
    const unpacked = join(dir, "unpacked");
    mkdirSync(unpacked);
    Bun.spawnSync(["tar", "-xzf", join(a, tgz), "-C", unpacked]);
    expect(readFileSync(join(unpacked, "parla-web-1.2.3/LICENSE-neteq-WebRTC"), "utf8")).toBe("webrtc text\n");
    expect(readFileSync(join(unpacked, "parla-web-1.2.3/LICENSE-videocall-rs-MIT"), "utf8")).toBe("mit text\n");
    // A call module without its upstream licence texts is not packed.
    const lacking = pack(join(dir, "out-c"), join(dir, "no-upstream"));
    expect(lacking.code).not.toBe(0);
    expect(lacking.out).toContain("LICENSE-APACHE");
    // No dist is an error.
    const none = Bun.spawnSync(["sh", join(root, "mise-tasks/web/release")], { cwd: root, env: { ...process.env, PARLA_WEB_DIST: join(dir, "nope") }, stdout: "pipe", stderr: "pipe" });
    expect(none.exitCode).not.toBe(0);
  });
});

describe("server release", () => {
  const server = config.packages[SERVER_APP];
  test("is component `server`, tagged server-vX.Y.Z, never the latest release", () => {
    expect(server.component).toBe("server");
    expect(server["include-component-in-tag"]).toBe(true);
    expect(server["make-latest"]).toBe(false);
    expect(server["changelog-path"]).toBe("CHANGELOG.md");
    expect(server["initial-version"]).toBe("0.0.1");
    expect(existsSync(join(root, SERVER_APP, "CHANGELOG.md"))).toBe(true);
    expect(read(join(SERVER_APP, "version.txt")).trim()).toBe(manifest[SERVER_APP] ?? server["initial-version"]);
  });
  test("has no additional-paths (release-please ignores it): a stamp file under the package carries the inputs, written on main by the stamps workflow", () => {
    expect(server["additional-paths"]).toBeUndefined();
    expect(existsSync(join(root, SERVER_APP, "inputs.sha256"))).toBe(true);
    expect((Bun.TOML.parse(read("mise.toml")) as any).tasks["server:stamp-check"]).toBeUndefined();
  });
  test("bumps its workspace version and, with one filter, every server crate's lock entry", () => {
    const files = server["extra-files"];
    expect(files).toEqual([
      { type: "toml", path: "Cargo.toml", jsonpath: "$.workspace.package.version" },
      { type: "toml", path: "Cargo.lock", jsonpath: "$.package[?(!@.source && @.version.value != '0.0.0')].version" },
    ]);
  });
  test("the lock filter selects exactly the server workspace crates", () => {
    // Server crates take the workspace version; the shared root crates in this
    // lock (protocol, call_crypto, ...) stay 0.0.0, so a version filter picks
    // the server's own crates, and a new crate needs no new entry.
    const dirs = [SERVER_APP, ...readdirSync(join(root, "crates/server")).map((d) => join("crates/server", d))];
    const names = dirs
      .filter((d) => existsSync(join(root, d, "Cargo.toml")))
      .map((d) => (Bun.TOML.parse(read(join(d, "Cargo.toml"))) as any).package.name as string)
      .sort();
    expect(names.length).toBeGreaterThanOrEqual(9);
    for (const d of dirs.filter((d) => existsSync(join(root, d, "Cargo.toml")))) {
      expect((Bun.TOML.parse(read(join(d, "Cargo.toml"))) as any).package.version, d).toEqual({ workspace: true });
    }
    const lock = Bun.TOML.parse(read("apps/server/Cargo.lock")) as any;
    const selected = lock.package
      .filter((x: any) => !x.source && x.version !== "0.0.0")
      .map((x: any) => x.name)
      .sort();
    expect(selected).toEqual(names);
  });
  test("the desktop release leaves the server lock alone: shared crates are unversioned", () => {
    const files = config.packages["."]["extra-files"];
    expect(files.some((f: any) => f.path === "/apps/server/Cargo.lock")).toBe(false);
    const lock = Bun.TOML.parse(read("apps/server/Cargo.lock")) as any;
    for (const name of ["protocol", "call_crypto"]) {
      expect(lock.package.find((x: any) => x.name === name)?.version, name).toBe("0.0.0");
    }
  });
  test("release-server.yml starts on the server's own tag, not from release.yml", () => {
    expect(workflow("release-server.yml")).toContain('tags: ["server-v*"]');
    expect(workflow("release.yml")).not.toContain("server_tag");
  });
  test("release-server.yml publishes from release-server on server-v tags, never as latest", () => {
    const wf = workflow("release-server.yml");
    expect(wf).toContain("environment: release-server");
    expect(wf).toContain("startsWith(github.ref, 'refs/tags/server-v')");
    expect(wf).toContain("gh release edit \"$TAG\" --draft=false --latest=false");
    expect(wf).toContain("x86_64-unknown-linux-gnu");
    expect(wf).toContain("aarch64-unknown-linux-gnu");
  });
  test("the desktop updater ignores server tags", () => {
    const src = readFileSync(join(root, "apps/desktop/src/updates/mod.rs"), "utf8");
    expect(src).not.toContain("server-v");
  });
  test("version-check accepts server-v<version> only when the server workspace and lock agree", () => {
    const dir = mkdtempSync(join(tmpdir(), "version-check-server-"));
    mkdirSync(join(dir, "apps/server"), { recursive: true });
    writeFileSync(
      join(dir, "apps/server/Cargo.lock"),
      `version = 4\n\n[[package]]\nname = "parla_server"\nversion = "1.2.3"\n\n[[package]]\nname = "parla_server_ext"\nversion = "1.2.3"\n`,
    );
    const meta = (v: string) => ({
      workspace_members: ["a", "b"],
      packages: [
        { id: "a", name: "parla_server", version: v },
        { id: "b", name: "parla_server_ext", version: "1.2.3" },
      ],
    });
    const run = (v: string, tag: string) => {
      const saved = join(dir, "metadata.json");
      writeFileSync(saved, JSON.stringify(meta(v)));
      const p = Bun.spawnSync(
        ["env", `PARLA_CARGO_METADATA_FILE=${saved}`, join(root, "mise-tasks/release/version-check"), tag],
        { cwd: dir, stdout: "pipe", stderr: "pipe" },
      );
      return { code: p.exitCode, out: p.stdout.toString() + p.stderr.toString() };
    };
    expect(run("1.2.3", "server-v1.2.3").code).toBe(0);
    expect(run("1.2.3", "server-v1.2.4").code).toBe(1);
    expect(run("1.2.2", "server-v1.2.3").code).toBe(1);
  });

  describe("embeds the browser app", () => {
    const wf = Bun.YAML.parse(workflow("release-server.yml")) as any;
    const runs = (job: any) => job.steps.map((s: any) => s.run ?? "").join("\n");
    test("the web job builds it from the tag's commit and hands dist and its SBOM to the build jobs", () => {
      const web = wf.jobs.web;
      expect(web.environment).toBeUndefined();
      expect(web.permissions).toEqual({ contents: "read" });
      expect(web.uses).toBe("./.github/workflows/web-dist.yml");
      expect(web.with).toEqual({ artifact: "release-server-web", embed: true });
      const dist = Bun.YAML.parse(workflow("web-dist.yml")) as any;
      expect(dist.jobs.build.steps[0].with.ref).toBe("${{ github.ref }}");
      expect(runs(dist.jobs.build)).toContain("mise run web:build");
      expect(runs(dist.jobs.build)).toContain("mise run web:release");
      // The embed layout the build jobs read: dist/ and parla-web.cdx.json.
      expect(runs(dist.jobs.build)).toContain("web-out/dist");
      expect(runs(dist.jobs.build)).toContain("web-out/parla-web.cdx.json");
      expect(JSON.stringify(web)).not.toContain("secrets.");
      const up = dist.jobs.build.steps.find((s: any) => s.uses?.startsWith("actions/upload-artifact"));
      expect(up.with.name).toBe("${{ inputs.artifact }}");
      // The publish job downloads only the per-target artifacts.
      expect("release-server-web").not.toMatch(/^release-server-.*-linux-gnu$/);
      expect(wf.jobs.build.needs).toBe("web");
      expect(wf.jobs["guest-page"]).toBeUndefined();
      expect(JSON.stringify(wf)).not.toContain("guest-page");
    });
    test("every target gets the app, builds with it and proves it serves it", () => {
      const build = wf.jobs.build;
      const dl = build.steps.find((s: any) => s.with?.name === "release-server-web");
      expect(dl.uses).toStartWith("actions/download-artifact@");
      const step = build.steps.find((s: any) => s.run?.includes("server:release --"));
      expect(step.env.PARLA_WEB_DIST).toBe("${{ github.workspace }}/web-handoff/dist");
      expect(step.env.PARLA_WEB_SBOM).toBe("${{ github.workspace }}/web-handoff/parla-web.cdx.json");
      const names = build.steps.map((s: any) => s.name);
      expect(names.indexOf("Check the archive serves the browser app")).toBeGreaterThan(names.indexOf("Build server"));
      expect(names.indexOf("Check the archive serves the browser app")).toBeLessThan(names.indexOf("Upload server build"));
      expect(runs(build)).toContain("mise run server:release-smoke -- ");
      for (const job of Object.values<any>(wf.jobs))
        for (const st of job.steps ?? []) {
          if (st.uses) expect(st.uses, st.uses).toMatch(/@[0-9a-f]{40}$/);
          if (st.run) expect(st.run, st.run).not.toContain("${{");
        }
    });
    test("the PR dry run starts on packaging inputs only; server.yml and CI build the sources", () => {
      const paths: string[] = wf.on.pull_request.paths;
      expect(paths).toContain("mise-tasks/server/release*");
      expect(paths).toContain("mise-tasks/web/release");
      for (const p of [".github/workflows/web-dist.yml", ".github/actions/setup/**", "release-please-config.json"]) expect(paths).toContain(p);
      for (const p of ["apps/server/**", "apps/web/**", "crates/server/**", "crates/core/protocol/**", "crates/core/call_crypto/**", "crates/providers/native/call_guest/**", "scripts/web/**", "mise-tasks/web/**", "mise.toml"])
        expect(paths).not.toContain(p);
    });
    test("a web-only change does not re-release the server: the stamp does not cover apps/web", () => {
      const dirs = inputDirs();
      expect(dirs.filter((d) => d.startsWith("apps/web"))).toEqual([]);
      expect(read("scripts/server-input-stamp.ts")).not.toContain("apps/web");
    });
    test("build.rs fails a release build without the client and only warns otherwise", () => {
      const src = read("crates/server/http/build.rs");
      expect(src).toContain("PARLA_RELEASE_BUILD");
      expect(src).toContain("rerun-if-env-changed=PARLA_RELEASE_BUILD");
      expect(src).toContain("cargo::warning=the web-client feature found no built client");
      expect(src).toContain("nor guest call links");
    });
    test("build.rs fails a release build on a client without a call module and warns otherwise", () => {
      const src = read("crates/server/http/build.rs");
      expect(src).toMatch(/PARLA_RELEASE_BUILD[\s\S]*has no call\/index\.html/);
      expect(src).toContain("cargo::warning=the web-client feature found a built client in");
      expect(src).not.toContain("GUEST_PAGE");
    });
    test("release.sh fails when the call module has no main-*.js", () => {
      const dir = mkdtempSync(join(tmpdir(), "server-release-"));
      const web = join(dir, "web");
      mkdirSync(join(web, "call/assets"), { recursive: true });
      writeFileSync(join(web, "index.html"), "x");
      writeFileSync(join(web, "call/index.html"), "x");
      const sbom = join(dir, "web.cdx.json");
      writeFileSync(sbom, "{}");
      const p = Bun.spawnSync(["sh", join(root, "mise-tasks/server/release"), "--", "x86_64-unknown-linux-gnu"], {
        cwd: root,
        env: { PATH: process.env.PATH!, PARLA_RELEASE_DRY_RUN: "1", PARLA_WEB_DIST: web, PARLA_WEB_SBOM: sbom },
        stdout: "pipe",
        stderr: "pipe",
      });
      expect(p.exitCode).toBe(1);
      expect(p.stderr.toString()).toContain("has no assets/main-*.js");
    });
    test("the smoke starts the server with the media relay (the guest page needs it)", () => {
      expect(read("mise-tasks/server/release-smoke")).toContain("PARLA_SERVER_MEDIA_RELAY=true");
    });
    const tmp = () => mkdtempSync(join(tmpdir(), "server-release-"));
    const dry = (env: Record<string, string>) => {
      const p = Bun.spawnSync(["sh", join(root, "mise-tasks/server/release"), "--", "x86_64-unknown-linux-gnu"], {
        cwd: root,
        env: { PATH: process.env.PATH!, PARLA_RELEASE_DRY_RUN: "1", ...env },
        stdout: "pipe",
        stderr: "pipe",
      });
      return { code: p.exitCode, out: p.stdout.toString(), err: p.stderr.toString() };
    };
    test("release.sh fails without the app build, its call module or its SBOM, and builds release with all", () => {
      const dir = tmp();
      const web = join(dir, "web");
      mkdirSync(web, { recursive: true });
      const sbom = join(dir, "web.cdx.json");
      writeFileSync(sbom, "{}");
      const noWeb = dry({ PARLA_WEB_DIST: web, PARLA_WEB_SBOM: sbom });
      expect(noWeb.code).toBe(1);
      expect(noWeb.err).toContain("no browser app build at " + web);
      writeFileSync(join(web, "index.html"), "x");
      // The guest join page is the app's call module: a release without it fails.
      const noCall = dry({ PARLA_WEB_DIST: web, PARLA_WEB_SBOM: sbom });
      expect(noCall.code).toBe(1);
      expect(noCall.err).toContain("no call module in the browser app build at " + join(web, "call"));
      mkdirSync(join(web, "call/assets"), { recursive: true });
      writeFileSync(join(web, "call/index.html"), "x");
      writeFileSync(join(web, "call/assets/main-0123456789abcdef.js"), "x");
      const noSbom = dry({ PARLA_WEB_DIST: web });
      expect(noSbom.code).toBe(1);
      expect(noSbom.err).toContain("no browser app SBOM");
      expect(dry({ PARLA_WEB_DIST: web, PARLA_WEB_SBOM: join(dir, "nope") }).code).toBe(1);
      const ok = dry({ PARLA_WEB_DIST: web, PARLA_WEB_SBOM: sbom });
      expect(ok.code).toBe(0);
      expect(ok.out).toContain(`env PARLA_WEB_DIST=${web} PARLA_RELEASE_BUILD=1 cargo build --release --locked -p parla_server`);
      expect(ok.out).toContain("--features web-client");
      expect(ok.out).not.toContain("guest-page");
      expect(ok.out).toMatch(/LICENSE-parla-web/);
      expect(ok.out).toContain("parla-web.cdx.json");
    });
    /** A loopback port the system says is free. */
    const freePort = () => {
      const l = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {} } });
      const { port } = l;
      l.stop(true);
      return port;
    };
    test("release-smoke.sh passes for an archive whose server serves the app and fails otherwise", async () => {
      const run = async (serves: boolean, withLicence = true, withCall = true, pick = freePort) => {
        const dir = tmp();
        const pkg = join(dir, "pkg/parla-server-1.0.0-x86_64-unknown-linux-gnu");
        mkdirSync(pkg, { recursive: true });
        // A stand-in server: bun answering the paths the smoke test asks for.
        const js = `
          const base = "http://" + process.env.PARLA_SERVER_ADDR;
          const serves = ${serves};
          Bun.serve({ hostname: "127.0.0.1", port: Number(process.env.PARLA_SERVER_ADDR.split(":")[1]), fetch(r) {
            const p = new URL(r.url).pathname;
            if (p === "/.well-known/parla") return Response.json(serves ? { web_url: base + "/app/", web: { version: "1" } } : { api_url: base });
            if (!serves) return new Response("no", { status: 404 });
            if (p === "/app/") return new Response('<html><script src="assets/parla_web_bg-0123456789abcdef.wasm"></script>', { headers: { "content-type": "text/html" } });
            if (p === "/app/assets/parla_web_bg-0123456789abcdef.wasm") return new Response("w");
            // Like the real binary: no guest page without the media relay.
            const relay = process.env.PARLA_SERVER_MEDIA_RELAY === "true";
            if (${withCall} && relay && p.startsWith("/call/") && !p.startsWith("/call/assets/"))
              return new Response('<script type="module" src="assets/main-0123456789abcdef.js"></script>', { headers: { "content-type": "text/html", "content-security-policy": "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'" } });
            if (${withCall} && relay && p === "/call/assets/main-0123456789abcdef.js") return new Response("j");
            return new Response("no", { status: 404 });
          } });`;
        writeFileSync(join(pkg, "server.js"), js);
        writeFileSync(join(pkg, "parla-server"), `#!/bin/sh\nexec "${process.execPath}" "$(dirname "$0")/server.js"\n`, { mode: 0o755 });
        writeFileSync(join(pkg, "LICENSE"), "l");
        if (withLicence) writeFileSync(join(pkg, "LICENSE-parla-web"), "l");
        writeFileSync(join(pkg, "parla-web.cdx.json"), "{}");
        const archive = join(dir, "a.tar.gz");
        Bun.spawnSync(["tar", "-czf", archive, "-C", join(dir, "pkg"), "parla-server-1.0.0-x86_64-unknown-linux-gnu"]);
        // A free port can be taken before the server binds it: then try another.
        for (let attempt = 1; ; attempt++) {
          // Not spawnSync: a port this process holds has to hang up on curl.
          const p = Bun.spawn(["sh", join(root, "mise-tasks/server/release-smoke"), "--", archive], {
            cwd: root,
            env: { ...process.env, PARLA_SMOKE_PORT: String(pick()), PARLA_SMOKE_WAIT_SECONDS: "10" },
            stdout: "pipe",
            stderr: "pipe",
          });
          const [err, code] = await Promise.all([new Response(p.stderr).text(), p.exited]);
          if (attempt === 3 || !err.includes("EADDRINUSE")) return { code, err };
        }
      };
      const good = await run(true);
      expect(good.err).toContain("PASS");
      expect(good.code).toBe(0);
      // The first port is taken: the run moves to another one.
      const held = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { open: (s) => void s.end(), data() {} } });
      let picks = 0;
      const busy = await run(true, true, true, () => (picks++ === 0 ? held.port : freePort()));
      held.stop(true);
      expect(busy.err).toContain("PASS");
      expect(busy.code).toBe(0);
      expect(picks).toBe(2);
      const none = await run(false);
      expect(none.code).toBe(1);
      expect(none.err).toContain("discovery does not advertise web_url");
      const noCall = await run(true, true, false);
      expect(noCall.code).toBe(1);
      expect(noCall.err).toContain("GET /call/<code> answered 404");
      const noLicence = await run(true, false);
      expect(noLicence.code).toBe(1);
      expect(noLicence.err).toContain("has no LICENSE-parla-web");
      expect(Bun.spawnSync(["sh", join(root, "mise-tasks/server/release-smoke")]).exitCode).toBe(2);
    }, 60_000);
  });
});
