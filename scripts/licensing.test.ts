import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, relative } from "node:path";

const root = join(import.meta.dir, "..");
const read = (path: string) => readFileSync(join(root, path), "utf8");

function filesUnder(dir: string): string[] {
  const out: string[] = [];
  const stack = [join(root, dir)];
  while (stack.length) {
    const current = stack.pop()!;
    for (const entry of readdirSync(current)) {
      const path = join(current, entry);
      if (statSync(path).isDirectory()) stack.push(path);
      else out.push(relative(root, path));
    }
  }
  return out;
}

// Every workspace manifest: root workspace members plus the guest plugin
// workspace, which has its own Cargo.toml.
function manifests(): { path: string; license: string }[] {
  const paths: string[] = ["Cargo.toml", "plugins/client/Cargo.toml"];
  for (const top of ["apps/desktop", "crates", "plugins/client/sdk-rust", "plugins/client/examples"]) {
    for (const file of filesUnder(top)) {
      if (file.endsWith("Cargo.toml")) paths.push(file);
    }
  }
  return [...new Set(paths)].map((path) => {
    const text = read(path);
    const direct = text.match(/^license\s*=\s*"([^"]+)"/m);
    const inherited = /^license\.workspace\s*=\s*true/m.test(text);
    return { path, license: direct?.[1] ?? (inherited ? "workspace" : "") };
  });
}

describe("licensing", () => {
  test("the repository licence texts are present and consistent", () => {
    const license = read("LICENSE");
    expect(license).toContain("Mozilla Public License Version 2.0");
    expect(read("LICENSE-APACHE")).toContain("Apache License");
    expect(read("LICENSE-MIT")).toContain("MIT License");
    expect(existsSync(join(root, "LICENSE-DOCS"))).toBe(true);
    expect(read("LICENSE-DOCS")).toContain("Creative Commons Attribution 4.0 International Public License");

    const notice = read("NOTICE");
    expect(notice).toContain("CC-BY-4.0");
    expect(notice).toContain("LICENSE-DOCS");
    expect(notice).toContain("Apache-2.0 OR MIT");

    const readme = read("README.md");
    expect(readme).toContain("LICENSE-DOCS");
    expect(readme).toContain("CC-BY-4.0");
    expect(readme).toContain("NOTICE");
  });

  test("NOTICE names every bundled asset group and the third-party code shipped in the app", () => {
    const notice = read("NOTICE").replace(/\s+/g, " ");
    for (const path of [
      "assets/brand",
      "assets/icons",
      "assets/themes",
      "assets/keymaps",
      "assets/settings",
      "assets/sounds",
      "assets/fonts",
      "site/public/favicon.svg",
      "site/public/shots",
      "crates/desktop/ui_testing/fonts",
    ]) {
      expect(notice).toContain(path);
    }
    for (const term of [
      "CC0-1.0",
      "SIL Open Font License",
      "OpenSSL",
      "AWS-LC",
      "SQLCipher",
      "libopus",
      "Unicode",
      "CDLA-Permissive-2.0",
    ]) {
      expect(notice).toContain(term);
    }
  });

  test("crate manifests agree with the licence map", () => {
    const rootLicense = read("Cargo.toml").match(/^license\s*=\s*"([^"]+)"/m)?.[1];
    const pluginLicense = read("plugins/client/Cargo.toml").match(/^license\s*=\s*"([^"]+)"/m)?.[1];
    expect(rootLicense).toBe("MPL-2.0");
    expect(pluginLicense).toBe("MPL-2.0");

    const permissive = new Set([
      "crates/plugins/parla_client_plugin_api/Cargo.toml",
      "crates/core/protocol/Cargo.toml",
      "crates/core/call_crypto/Cargo.toml",
      "plugins/client/sdk-rust/Cargo.toml",
      "plugins/client/examples/hello-command/Cargo.toml",
      "plugins/client/examples/todo-check/Cargo.toml",
    ]);
    expect(manifests().map((m) => m.path)).toContain("apps/desktop/Cargo.toml");
    for (const { path, license } of manifests()) {
      if (path === "Cargo.toml") continue;
      // The server crates are Elastic-2.0, their own workspace (docs/server).
      if (path.startsWith("crates/server/")) continue;
      const resolved = license === "workspace"
        ? path.startsWith("plugins/") && !path.startsWith("plugins/client/examples/hello-command")
          ? pluginLicense
          : rootLicense
        : license;
      expect(resolved, path).toBe(permissive.has(path) ? "Apache-2.0 OR MIT" : "MPL-2.0");
    }
  });

  test("the vendored GPUI Fast crates are Apache-2.0, unpatched upstream text, and named in NOTICE", () => {
    const notice = read("NOTICE").replace(/\s+/g, " ");
    expect(notice).toContain("third_party/gpui");
    expect(read("docs/licensing.md")).toContain("third_party/gpui");
    for (const name of ["gpui-fast", "gpui-fast-web", "gpui-fast-macos"]) {
      const manifest = read(`third_party/gpui/${name}/Cargo.toml`);
      expect(manifest, name).toMatch(/^license = "Apache-2\.0"$/m);
      expect(read(`third_party/gpui/${name}/LICENSE`), name).toContain("Apache License");
    }
    expect(read("third_party/gpui/README.md")).toContain("Apache-2.0");
  });

  test("the vendored gpui-base is Apache-2.0, named in NOTICE, and the copy cargo builds", () => {
    expect(read("NOTICE").replace(/\s+/g, " ")).toContain("third_party/gpui-base");
    expect(read("docs/licensing.md")).toContain("third_party/gpui-base");
    expect(read("third_party/gpui-base/README.md")).toContain("Apache-2.0");
    expect(read("third_party/gpui-base/gpui-base/LICENSE-APACHE")).toContain("Apache License");
    const manifest = read("third_party/gpui-base/gpui-base/Cargo.toml");
    expect(manifest).toMatch(/^license = "Apache-2\.0"$/m);
    expect(manifest).toContain("Modified by the Parla contributors");
    // A `source` means cargo resolved crates.io and silently ignores the vendored copy.
    const locked = (Bun.TOML.parse(read("Cargo.lock")) as any).package.filter((p: any) => p.name === "gpui-base");
    expect(locked.map((p: any) => [p.version, p.source])).toEqual([["1.0.0", undefined]]);
  });

  test("bundled assets are original or have a licence next to them, and none is a Slack asset", () => {
    for (const file of filesUnder("assets").concat(filesUnder("site/public"))) {
      expect(file.toLowerCase()).not.toContain("slack");
      if (!/\.(svg|json|jsonc|md|txt)$/.test(file)) continue;
      expect(read(file).toLowerCase()).not.toContain("slack");
    }
    // The sounds say how they are made and that they are CC0, next to the
    // files, and each one is named there.
    const sounds = read("assets/sounds/README.md");
    expect(sounds).toContain("CC0 1.0");
    expect(existsSync(join(root, "scripts/gen-sounds.ts"))).toBe(true);
    for (const wav of readdirSync(join(root, "assets/sounds")).filter((f) => f.endsWith(".wav"))) {
      expect(sounds, wav).toContain(`\`${wav}\``);
    }
    // Every bundled font has its OFL text next to it.
    for (const dir of ["assets/fonts", "crates/desktop/ui_testing/fonts"]) {
      const files = readdirSync(join(root, dir));
      const licenses = files.filter((f) => /LICENSE|OFL/.test(f));
      for (const font of files.filter((f) => f.endsWith(".ttf"))) {
        const family = font.split("-")[0];
        expect(licenses.some((f) => f.toLowerCase().includes(family.toLowerCase())), font).toBe(true);
      }
    }
    // Fixture images are generated, not third-party artwork.
    expect(read("crates/core/domain/src/test_support/fixture.rs")).toContain(
      "Everything is generated; nothing comes from a real workspace.",
    );
  });

  test("the bundled NOTICE starts with the project notice, then the crate licences", () => {
    const task = read("mise-tasks/release/notice");
    expect(task).toContain("cat NOTICE > \"$out\"");
    expect(task).toContain("cargo about generate about.hbs >> \"$out\"");
  });

  // cargo-about runs only in release builds, so a licence allowed in deny.toml
  // (checked on every PR) but missing from about.toml breaks every release.
  test("about.toml accepts exactly the licences deny.toml allows", () => {
    const deny = (Bun.TOML.parse(read("deny.toml")) as { licenses: { allow: string[] } }).licenses.allow;
    const about = (Bun.TOML.parse(read("about.toml")) as { accepted: string[] }).accepted;
    expect([...about].sort()).toEqual([...deny].sort());
  });
});

// A provider's official logo identifies that provider and nothing else, so it
// ships inside the provider's crate, and NOTICE says whose trademark it is.
describe("provider logos", () => {
  test("live in the provider's crate and are attributed in NOTICE", () => {
    const logo = "crates/providers/slack/provider/assets/provider-logo.svg";
    expect(existsSync(join(root, logo))).toBe(true);
    const notice = read("NOTICE").replace(/\s+/g, " ");
    expect(notice).toContain(logo);
    expect(notice).toContain("trademark of Slack Technologies, LLC");
  });
});
