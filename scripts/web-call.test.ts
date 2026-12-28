// The call module of the browser app (apps/web/call, package parla_web_call): its
// own cargo workspace, the build script that emits apps/web/dist/call, and the
// places that must know about it. It is the only copy of the guest call page: the
// standalone page the server used to build (apps/server/guest-page) is gone.
import { describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { existsSync, lstatSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { classify } from "./changes";

const root = join(import.meta.dir, "..");
const read = (f: string) => readFileSync(join(root, f), "utf8");
const toml = (f: string) => Bun.TOML.parse(read(f)) as any;
const app = toml("apps/web/Cargo.toml").target['cfg(target_arch = "wasm32")'].dependencies;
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
    expect(wasm["wasm-bindgen"]).toBe(app["wasm-bindgen"]);
    expect(wasm["web-sys"].version).toBe(app["web-sys"].version);
    expect(wasm["videocall-client"].version).toBe("=7.0.0");
    expect(m.patch["crates-io"]["videocall-client"].path).toBe(".upstream/videocall-client");
  });

  test("the glue, the patches and the page are there, the patches byte for byte", () => {
    for (const f of ["src/lib.rs", "src/web/mod.rs", "web/index.html", "web/style.css", "patches/0001-frame-crypto-hook.patch", ".cargo/config.toml", ".gitignore"]) {
      expect(existsSync(join(root, "apps/web/call", f)), f).toBe(true);
    }
    // The patches are applied to the upstream source verbatim (hk leaves them alone): any edit is
    // deliberate and updates these digests with the patch.
    const sha = (f: string) => createHash("sha256").update(readFileSync(join(root, "apps/web/call/patches", f))).digest("hex");
    expect(readdirSync(join(root, "apps/web/call/patches")).sort()).toEqual(["0001-frame-crypto-hook.patch", "0002-pcm-worklet-from-a-file.patch"]);
    expect(sha("0001-frame-crypto-hook.patch")).toBe("d69c9e7b574bfa4188a61b31d700645778a8b3dc6600e0a8498cd5a223fd17bb");
    expect(sha("0002-pcm-worklet-from-a-file.patch")).toBe("b81defedf877dc4182763b7e47d213fe0dca70318e58e8786b7d9bc6ec51749e");
    expect(read("apps/web/call/.gitignore")).toContain(".upstream/");
  });

  test("the member driver is the glue's own hook: two tagged lines in the page glue, the driver in its own file", () => {
    const glue = read("apps/web/call/src/web/mod.rs");
    expect(glue).toContain("mod member; // member hook");
    expect(glue).toContain('get_element_by_id("s-done").is_none()');
    expect(existsSync(join(root, "apps/web/call/src/web/member.rs"))).toBe(true);
  });

  test("there is no standalone guest page left in the server", () => {
    expect(existsSync(join(root, "apps/server/guest-page"))).toBe(false);
    expect(existsSync(join(root, "mise-tasks/server/guest-page"))).toBe(false);
    const mise = Object.keys(toml("mise.toml").tasks);
    expect(mise.filter((t) => /^server:guest-page(-prepare|-check)?$/.test(t))).toEqual([]);
    expect(toml("apps/server/Cargo.toml").features["guest-page"]).toBeUndefined();
  });
});

describe("the member driver of the call module", () => {
  const src = read("apps/web/call/src/web/member.rs");
  test("exports the member call and keeps the access token on the host's side", () => {
    expect(src).toContain('js_name = memberStart');
    for (const m of ["roster", "keyPackage", "commit", "welcome", "resync", "setMic", "setCamera", "layout", "retry", "leave"]) {
      expect(src, m).toMatch(new RegExp(`(pub fn ${m.replace(/[A-Z]/g, (c) => "_" + c.toLowerCase())}\\b|js_name = ${m}\\b)`));
    }
    // The host makes the requests; nothing here knows a bearer token or a header.
    expect(src).not.toMatch(/authorization|bearer|access_token|Headers/i);
    // The key is zeroed once copied, and no secret is formatted into a log line.
    expect(src).toContain("Zeroizing");
    expect(src).not.toMatch(/log::\w+!\([^)]*\{(key|seed|ticket)/i);
  });
  test("starts no timer of its own at load and ends every one on leave", () => {
    expect(src).not.toContain("wasm_bindgen(start)");
    for (const t of ["wake", "deadline", "connect_wait", "tick"]) expect(src, t).toMatch(new RegExp(`self\\.${t}\\.(take|replace)\\(`));
  });
  test("is glue only: the decisions are the driver's, with their tests in call_member", () => {
    // Request deadlines, the link, rejoins and where a Retry goes are tested on the host in
    // crates/providers/native/call_member/tests/driver.rs; none is decided here.
    expect(src).toContain("native_call_member::driver");
    expect(src).not.toMatch(/MAX_REJOINS|Link::|Host::Retry|Host::Leave|\.rejoins\b|asking_rejoin/);
    expect(read("crates/providers/native/call_member/tests/it.rs")).toContain("mod driver;");
  });
  test("calls the host only from a task of its own, never from a handler", () => {
    // The host's callbacks run in `emit` (state) and `tell_media`, which only `flush` calls, from
    // a spawned task; a host that calls `leave` or `setMic` from them finds nothing borrowed.
    const count = (re: RegExp) => (src.match(re) ?? []).length;
    expect(count(/"onState"/g)).toBe(1);
    expect(count(/"setMedia"/g)).toBe(1);
    expect(count(/self\.emit\(\)/g) + count(/m\.emit\(\)/g)).toBe(1);
    expect(count(/\.tell_media\(\)/g)).toBe(1);
    expect(src).toMatch(/fn flush\([^)]*\)[\s\S]*?Notify::State => self\.emit\(\)[\s\S]*?Notify::Media => self\.tell_media\(\)/);
  });
  test("a refused cfg never quotes its values", () => {
    // Errors given to the host are fixed texts: no serde or key error text is passed on.
    expect(src).not.toMatch(/JsValue::from_str\(&(e\.to_string|format!)/);
    expect(src).not.toMatch(/map_err\(\|e\|/);
  });
});

describe("web build of the call module", () => {
  const web = read("mise-tasks/web/build");

  test("pins the upstream of the call module exactly", () => {
    const pins: Record<string, string> = {
      REV: "19a0c87da044b5b25614f79726694d2e57427607",
      UPSTREAM: "https://github.com/security-union/videocall-rs.git",
      WASM_BINDGEN: app["wasm-bindgen"].slice(1),
      BINARYEN: "133",
      CLIENT_CRATE: "https://static.crates.io/crates/videocall-client/videocall-client-7.0.0.crate",
      CLIENT_SHA256: "08d8ef1d264977cf01d46c54cfae8dfe36d0d72caae58a5b4a53eb847d918b64",
    };
    for (const [k, v] of Object.entries(pins)) expect(pinned(web, k), k).toBe(v);
  });

  test("runs cargo deny on the call workspace and on the upstream workers, and the same upstream steps", () => {
    expect(web).toContain("cargo deny --locked check");
    expect(web).toContain("apps/web/call");
    expect(web).toContain("deny_upstream neteq");
    expect(web).toContain("deny_upstream videocall-codecs");
    expect(web).toContain("deny_upstream videocall-mic-encoder");
    expect(web).toContain("git apply --whitespace=nowarn");
    expect(web).toContain("pin anyhow 1.0.100 1.0.105");
    expect(web).toContain("pin serde_json 1.0.145 1.0.157");
    expect(web).toContain("matomo");
  });

  test("binaryen is one exact version, the same in the script and in mise, and checked against the installed wasm-opt", () => {
    const mise = toml("mise.toml");
    const tool = read("mise-tasks/web/build").match(/^#MISE tools=.*"aqua:WebAssembly\/binaryen"="([^"]+)"/m)![1];
    expect(tool).toMatch(/^\d+(\.\d+){0,3}$/);
    expect(tool).toBe(pinned(web, "BINARYEN")!.replace(/#.*/, ""));
    // Not a Homebrew or system install: the installed wasm-opt must report the pinned version.
    expect(web).toContain("wasm-opt --version");
    expect(web).toMatch(/\[ "\$have_opt" = "\$BINARYEN" \]/);
  });

  test("every wasm of the call module and its workers gets a wasm-opt -Oz pass with the features wasm-bindgen emits", () => {
    expect(web).toContain("wasm-opt -Oz");
    expect(web).toMatch(/for f in "\$call_work"\/bg\/\*\.wasm/);
    const loop = web.slice(web.indexOf('for f in "$call_work"/bg/*.wasm'));
    const pass = loop.slice(0, loop.indexOf("done"));
    for (const flag of [
      "--enable-bulk-memory",
      "--enable-bulk-memory-opt",
      "--enable-call-indirect-overlong",
      "--enable-multivalue",
      "--enable-mutable-globals",
      "--enable-nontrapping-float-to-int",
      "--enable-reference-types",
      "--enable-sign-ext",
    ]) {
      expect(pass, flag).toContain(flag);
    }
  });

  test("emits dist/call with hashed assets, and the deny skip switch covers it", () => {
    expect(web).toContain("cout=$out/call");
    expect(web).toContain("PARLA_WEB_SKIP_DENY");
  });

  test("a mise task prepares the upstream source for plain cargo commands in apps/web/call", () => {
    const mise = toml("mise.toml");
    expect(mise.tasks["web:call-prepare"].run).toBe("mise run web:build -- --call-prepare");
    expect(read("mise-tasks/web/build")).toContain("aqua:WebAssembly/binaryen");
  });

  test("web:call-clippy lints the module for wasm32 with warnings denied, after preparing upstream", () => {
    const task = read("mise-tasks/web/call-clippy");
    expect(task).toContain('#MISE depends=["web:call-prepare"]');
    expect(task).toContain("cd apps/web/call");
    expect(task).toContain("cargo clippy --locked --target wasm32-unknown-unknown -- -D warnings");
    expect(lstatSync(join(root, "mise-tasks/web/call-clippy")).mode & 0o111).not.toBe(0);
  });

  test("ci.yml runs web:call-clippy in web-check, which a change to the module turns on", () => {
    const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
    expect(ci.jobs["web-check"].steps.some((s: any) => s.run === "mise run web:call-clippy")).toBe(true);
    for (const f of ["apps/web/call/src/web/mod.rs", "apps/web/call/Cargo.lock", "apps/web/call/patches/x.patch"]) {
      expect(classify([f]).rust, f).toBe(true);
    }
  });
});

describe("what must know about the call module", () => {
  test("the desktop release leaves the call module's lock alone: its shared crates are unversioned", () => {
    const config = JSON.parse(read("release-please-config.json"));
    const files = config.packages["."]["extra-files"];
    expect(files.some((f: any) => f.path === "/apps/web/call/Cargo.lock")).toBe(false);
    const lock = Bun.TOML.parse(read("apps/web/call/Cargo.lock")) as any;
    for (const name of ["protocol", "call_crypto", "native_call_guest", "native_call_member"]) {
      const p = lock.package.find((x: any) => x.name === name);
      expect(p?.version, name).toBe("0.0.0");
    }
  });

  // A path package at the desktop workspace version moves with every desktop release. The call
  // module's lock must hold none: its shared crates are unversioned (0.0.0), so a release never
  // has to touch this lock (and a missed entry cannot break a `--locked` build).
  test("no path package in the call module's lock carries the desktop workspace version", () => {
    const version = toml("Cargo.toml").workspace.package.version as string;
    const stale = ((toml("apps/web/call/Cargo.lock") as any).package as any[])
      .filter((p) => !p.source && p.version === version)
      .map((p) => p.name);
    expect(stale).toEqual([]);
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

describe("CI cache of the call module", () => {
  const action = read(".github/actions/setup/action.yml");
  const ci = read(".github/workflows/ci.yml");
  const jobs = () => {
    const body = ci.slice(ci.indexOf("\njobs:"));
    return body.split(/\n  (?=[a-z][a-z0-9-]*:\n)/).slice(1);
  };

  test("the setup action can cache the call workspace, keyed by its lockfile, only when asked", () => {
    expect(action).toContain("rust-cache-web-call:");
    expect(action).toContain("if: inputs.rust == 'true' && inputs.rust-cache-web-call == 'true'");
    expect(action).toContain("workspaces: apps/web/call -> ../../../target/web-call-wasm");
    // The shared entry's workspaces are untouched, so every other job keeps its key.
    expect(action).toContain("workspaces: |\n          . -> target\n          plugins/client -> target/build\n          plugins/client -> target/test\n        cache-bin");
    // rust-cache keys each workspace by its own Cargo.lock; the call workspace has one.
    expect(existsSync(join(root, "apps/web/call/Cargo.lock"))).toBe(true);
  });

  test("the web-build job asks for it and no other job does", () => {
    const asking = jobs().filter((j) => j.includes("rust-cache-web-call"));
    expect(asking).toHaveLength(1);
    expect(asking[0]).toMatch(/^web-build:/);
  });
});

describe("third-party notices of the call module", () => {
  const notice = read("NOTICE").replace(/\s+/g, " ");
  test("NOTICE names the upstream videocall client, its pinned revision and licences", () => {
    const rev = pinned(read("mise-tasks/web/build"), "REV")!.replace(/#.*/, "");
    expect(notice).toContain("security-union/videocall-rs");
    expect(notice).toContain(rev);
    expect(notice).toContain("MIT OR Apache-2.0");
    expect(notice).toContain("neteq");
    expect(notice).toContain("(MIT OR Apache-2.0) AND BSD-3-Clause");
    expect(notice).toContain("LICENSE-neteq-WebRTC");
  });
});

describe("docs of the call module", () => {
  test("AGENTS.md (CLAUDE.md is its symlink) places apps/web/call in the layout", () => {
    expect(lstatSync(join(root, "CLAUDE.md")).isSymbolicLink()).toBe(true);
    const agents = read("AGENTS.md").replace(/\s+/g, " ");
    expect(agents).toContain("`apps/web/call`");
    expect(agents).toContain("own Cargo workspace");
  });
  test("CONTRIBUTING.md says web:serve needs the network on its first run", () => {
    expect(read("CONTRIBUTING.md").replace(/\s+/g, " ")).toMatch(/web:serve[^.]*(needs|requires) (the )?network on (its|the) first run/);
  });
});

describe("the guest call smoke", () => {
  const mise = toml("mise.toml").tasks;
  test("runs from apps/web/call/smoke against the app build, with the system's Chrome", () => {
    for (const f of ["smoke.ts", "package.json", "bun.lock"]) expect(existsSync(join(root, "apps/web/call/smoke", f)), f).toBe(true);
    const sh = read("mise-tasks/server/guest-page-smoke");
    expect(sh).toContain('#MISE depends=["web:build"]');
    expect(sh).toContain("apps/web/call/smoke");
    expect(sh).toContain("--features web-client");
    expect(sh).not.toContain("--features guest-page");
    expect(sh).not.toContain("playwright install");
    expect(read("apps/web/call/smoke/smoke.ts")).toContain("executablePath");
  });
  test("the interop task is gone (its example does not exist)", () => {
    expect(mise["server:guest-page-interop"]).toBeUndefined();
    expect(existsSync(join(root, "crates/providers/native/provider/examples/interop_member.rs"))).toBe(false);
    expect(read("mise-tasks/server/guest-page-smoke")).not.toContain("interop_member");
  });
  test("the smoke fails on a console error, a failed request and a policy violation", () => {
    const smoke = read("apps/web/call/smoke/smoke.ts");
    expect(smoke).toContain("securitypolicyviolation");
    expect(smoke).toContain("requestfailed");
    expect(smoke).toContain("no console error or failed request");
    expect(smoke).not.toContain("SMOKE_INTEROP");
  });
  test("the call page names an icon, so no page asks for /favicon.ico", () => {
    expect(read("apps/web/call/web/index.html")).toContain('<link rel="icon" href="data:,">');
  });
  test("the web-build job of ci.yml covers the call module; the server workflow, which compiles neither it nor call_guest, does not watch them", async () => {
    const { classify } = await import("./changes");
    expect(classify(["apps/web/call/src/lib.rs"]).rust).toBe(true);
    expect(classify(["crates/providers/native/call_guest/src/lib.rs"]).rust).toBe(true);
    const ci = Bun.YAML.parse(read(".github/workflows/ci.yml")) as any;
    expect(ci.jobs["web-build"].if).toBe("needs.changes.outputs.rust == 'true'");
    expect(ci.jobs["web-build"].steps.some((st: any) => st.run === "mise run web:build")).toBe(true);
    const server = read(".github/workflows/server.yml");
    expect(server).not.toContain("apps/web/call/**");
    expect(server).not.toContain("call_guest/**");
  });
});
