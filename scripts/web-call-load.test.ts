import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

// The browser app loads the call module lazily: its address is a <meta> that
// build.sh fills in once the module is built, and boot.js imports it on the
// first call only (docs/specs/2026-12-05-web-client-design.md, calls).
const root = join(import.meta.dir, "..");
const read = (p: string) => readFileSync(join(root, p), "utf8");
const html = read("apps/web/web/index.html");
const boot = read("apps/web/web/boot.js");
const build = read("mise-tasks/web/build");

describe("the call module's address", () => {
  test("index.html names it in two metas, as a path under the app's", () => {
    expect(html).toContain('<meta name="parla-call-js" content="@PATH@../call/assets/@CALLJS@" />');
    expect(html).toContain(
      '<meta name="parla-call-wasm" content="@PATH@../call/assets/@CALLWASM@" />',
    );
  });

  test("index.html names the three files the module reads from its page", () => {
    for (const [name, key] of [
      ["parla-call-neteq-worker", "CALLNETEQ"],
      ["parla-call-codecs-worker", "CALLCODECS"],
      ["parla-call-track-processor", "CALLTP"],
      ["parla-call-pcm-worklet", "CALLPCM"],
    ]) {
      expect(html).toContain(`<meta name="${name}" content="@PATH@../call/assets/@${key}@" />`);
      expect(build).toContain(`s|@${key}@|`);
    }
  });

  test("nothing preloads it", () => {
    for (const line of html.split("\n")) {
      if (/<link/.test(line)) expect(line).not.toMatch(/call/);
    }
  });

  test("build.sh fills the metas after the module is built, with its hashed names", () => {
    const built = build.indexOf('cwasm=$(put "$call_work/bg/parla_web_call_bg.wasm"');
    const filled = build.indexOf("s|@CALLJS@|");
    expect(built).toBeGreaterThan(0);
    expect(filled).toBeGreaterThan(built);
    expect(build.indexOf("s|@CALLWASM@|")).toBeGreaterThan(built);
    // The glue and the wasm are the module's own files, not main.js (the guest page's).
    expect(build).toMatch(/@CALLJS@\|\$cglue\|/);
    expect(build).toMatch(/@CALLWASM@\|\$cwasm\|/);
  });

  test("the early placeholder check leaves the two for later and the final one does not", () => {
    expect(build).toContain("@CALLJS@|@CALLWASM@");
    expect(build).toContain("still has a placeholder");
  });
});

describe("boot.js loader", () => {
  const start = boot.indexOf("parlaCall");

  test("exposes a loader", () => {
    expect(start).toBeGreaterThan(0);
    expect(boot).toMatch(/globalThis\.parlaCall\s*=/);
  });

  test("imports the call module inside the loader function only", () => {
    const imports = [...boot.matchAll(/import\(meta\("parla-call-js"\)\)/g)];
    expect(imports.length).toBe(1);
    const at = imports[0].index!;
    const before = boot.slice(0, at);
    // The nearest function opener before the import is the loader's arrow.
    expect(before.lastIndexOf("const loadCall = ")).toBeGreaterThan(before.lastIndexOf("\n\n"));
    // No top-level await of it.
    expect(boot).not.toMatch(/^await .*call/im);
  });

  test("puts the module's page elements in before importing it", () => {
    // The module reads its worker addresses from <link id="..."> elements and
    // the capture polyfill from <script id="track-processor">.
    const at = boot.indexOf('import(meta("parla-call-js"))');
    const before = boot.slice(boot.indexOf("const loadCall"), at);
    for (const id of ["neteq-worker", "codecs-worker", "track-processor", "pcm-worklet"]) {
      expect(before).toContain(id);
    }
  });

  test("starts the module's wasm with the second meta and fails soft", () => {
    expect(boot).toContain('meta("parla-call-wasm")');
    expect(boot).toMatch(/loading = undefined/);
  });
});
