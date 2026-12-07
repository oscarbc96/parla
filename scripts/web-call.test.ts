// The call module of the browser app (apps/web/call, package parla_web_call): its
// own cargo workspace, the build script that emits apps/web/dist/call, and the
// places that must know about it. The old guest page (apps/server/guest-page) stays
// until its removal (design 8), so the two copies of what they share must not drift.
import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const read = (f: string) => readFileSync(join(root, f), "utf8");
const toml = (f: string) => Bun.TOML.parse(read(f)) as any;
const pinned = (script: string, name: string) => new RegExp(`^${name}=(\\S+)`, "m").exec(script)?.[1];

describe("apps/web/call", () => {
  const m = toml("apps/web/call/Cargo.toml");

  test("is its own workspace, outside the root one, under the web client's licence", () => {
    expect(m.workspace).toBeDefined();
    expect(m.package.name).toBe("parla_web_call");
    expect(m.package.license).toBe("MPL-2.0");
    expect(m.package.publish).toBe(false);
    expect(existsSync(join(root, "apps/web/call/Cargo.lock"))).toBe(true);
    expect(existsSync(join(root, "apps/web/call/deny.toml"))).toBe(true);
    const rootMembers: string[] = toml("Cargo.toml").workspace.members;
    expect(rootMembers.some((x) => x.startsWith("apps/web/call"))).toBe(false);
  });

  test("the root cargo metadata does not see it", () => {
    const r = Bun.spawnSync(["cargo", "metadata", "--no-deps", "--format-version", "1", "--offline"], { cwd: root, maxBuffer: 1 << 28 });
    expect(r.exitCode).toBe(0);
    const names = (JSON.parse(r.stdout.toString()).packages as { name: string }[]).map((p) => p.name);
    expect(names).toContain("parla_web");
    expect(names).not.toContain("parla_web_call");
  }, 120_000);

  test("depends on the shared guest logic by path and pins the wasm family", () => {
    expect(m.dependencies.native_call_guest.path).toBe("../../../crates/providers/native/call_guest");
    const wasm = m.target['cfg(target_arch = "wasm32")'].dependencies;
    expect(wasm["wasm-bindgen"]).toBe("=0.2.130");
    expect(wasm["web-sys"].version).toBe("=0.3.107");
    expect(wasm["videocall-client"].version).toBe("=6.0.1");
    expect(m.patch["crates-io"]["videocall-client"].path).toBe(".upstream/videocall-client");
  });

  test("the glue, the patch and the page are there; the old copies are untouched twins", () => {
    for (const f of ["src/lib.rs", "src/web/mod.rs", "web/index.html", "web/style.css", "patches/0001-frame-crypto-hook.patch", ".cargo/config.toml", ".gitignore"]) {
      expect(existsSync(join(root, "apps/web/call", f)), f).toBe(true);
    }
    // Until B6 removes the old page, the patch is the same bytes.
    expect(read("apps/web/call/patches/0001-frame-crypto-hook.patch")).toBe(read("apps/server/guest-page/patches/0001-frame-crypto-hook.patch"));
    expect(read("apps/web/call/.gitignore")).toContain(".upstream/");
  });
});

describe("web build of the call module", () => {
  const web = read("scripts/web/build.sh");
  const old = read("scripts/server/guest-page.sh");

  test("keeps the upstream pins of the guest page build exactly", () => {
    for (const k of ["REV", "UPSTREAM", "WASM_BINDGEN", "BINARYEN", "CLIENT_CRATE", "CLIENT_SHA256"]) {
      expect(pinned(web, k), k).toBe(pinned(old, k));
      expect(pinned(web, k), k).toBeTruthy();
    }
  });

  test("runs cargo deny on the call workspace and on the upstream workers, and the same upstream steps", () => {
    expect(web).toContain("cargo deny --locked check");
    expect(web).toContain("apps/web/call");
    expect(web).toContain("deny_upstream neteq");
    expect(web).toContain("deny_upstream videocall-codecs");
    expect(web).toContain("deny_upstream videocall-mic-encoder");
    expect(web).toContain("git apply --whitespace=nowarn");
    expect(web).toContain("pin anyhow 1.0.100 1.0.105");
    expect(web).toContain("matomo");
    expect(web).toContain("wasm-opt -Oz");
    expect(web).toContain("--enable-call-indirect-overlong");
  });

  test("emits dist/call with hashed assets, and the deny skip switch covers it", () => {
    expect(web).toContain("cout=$out/call");
    expect(web).toContain("PARLA_WEB_SKIP_DENY");
  });

  test("a mise task prepares the upstream source for plain cargo commands in apps/web/call", () => {
    const mise = toml("mise.toml");
    expect(mise.tasks["web:call-prepare"].run).toContain("scripts/web/build.sh --call-prepare");
    expect(Object.keys(mise.tasks["web:build"].tools)).toContain("aqua:WebAssembly/binaryen");
  });
});

describe("what must know about the call module", () => {
  test("the desktop release bumps the workspace-versioned entries of its lock", () => {
    const config = JSON.parse(read("release-please-config.json"));
    const files = config.packages["."]["extra-files"];
    const lock = Bun.TOML.parse(read("apps/web/call/Cargo.lock")) as any;
    for (const name of ["parla_protocol", "parla_call_crypto", "native_call_guest"]) {
      expect(files).toContainEqual({ type: "toml", path: "/apps/web/call/Cargo.lock", jsonpath: `$.package[?(@.name.value == '${name}')].version` });
      expect(lock.package.some((p: any) => p.name === name), name).toBe(true);
    }
  });

  test("the formatter leaves the patch's context lines alone", () => {
    expect(read("hk.pkl")).toContain("apps/web/call/patches/*.patch");
  });

  test("the web input stamp covers the crates the call module builds from", async () => {
    const { callInputDirs } = await import("./web-input-stamp");
    const dirs = callInputDirs(root);
    for (const d of ["crates/providers/native/call_guest", "crates/core/protocol", "crates/core/call_crypto"]) expect(dirs).toContain(d);
    expect(dirs.some((d) => d.startsWith("apps/"))).toBe(false);
  });
});
