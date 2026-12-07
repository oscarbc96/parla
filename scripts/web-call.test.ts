// The call module of the browser app (apps/web/call, package parla_web_call): its
// own cargo workspace, the build script that emits apps/web/dist/call, and the
// places that must know about it. The old guest page (apps/server/guest-page) stays
// until its removal (design 8), so the two copies of what they share must not drift.
import { describe, expect, test } from "bun:test";
import { existsSync, lstatSync, readdirSync, readFileSync } from "node:fs";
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

describe("the two copies of the guest page glue do not drift", () => {
  const A = "apps/server/guest-page";
  const B = "apps/web/call";
  // The browser app's copy carries two tagged hook lines for the member driver
  // (`src/web/member.rs`, which the guest page does not have): the module declaration and the
  // guard that keeps the guest flow to the guest page. Everything else is the same bytes.
  const unhooked = (src: string) =>
    src
      .replace(/^mod member; \/\/ member hook\n/m, "")
      .replace(/^[ \t]*\/\/ member hook:[^\n]*\n[ \t]*if doc\.get_element_by_id\("s-done"\)\.is_none\(\) \{\n[ \t]*return;\n[ \t]*\}\n/m, "");
  test("the glue, the page, the cargo config and the patches are the same bytes", () => {
    for (const f of ["src/web/mod.rs", "web/index.html", "web/style.css", ".cargo/config.toml", "patches/0001-frame-crypto-hook.patch", "patches/0002-pcm-worklet-from-a-file.patch"]) {
      const mine = f === "src/web/mod.rs" ? unhooked(read(`${B}/${f}`)) : read(`${B}/${f}`);
      expect(mine, f).toBe(read(`${A}/${f}`));
    }
    // The hook is exactly those two lines, and the member driver is only in the app's copy.
    expect(read(`${B}/src/web/mod.rs`)).toContain("mod member; // member hook");
    expect(read(`${B}/src/web/mod.rs`)).toContain('get_element_by_id("s-done").is_none()');
    expect(existsSync(join(root, A, "src/web/member.rs"))).toBe(false);
    expect(existsSync(join(root, B, "src/web/member.rs"))).toBe(true);
    const patches = (d: string) => readdirSync(join(root, d, "patches")).sort();
    expect(patches(B)).toEqual(patches(A));
    for (const f of patches(B)) expect(read(`${B}/patches/${f}`), f).toBe(read(`${A}/patches/${f}`));
  });

  test("Cargo.lock is the same apart from the package's own name, its position and the member driver's crates", () => {
    // The member driver is the app copy's own: its engine crate and the dependencies the
    // package takes for it (the other two are in both locks already, through the guest).
    const memberOnly = ["native_call_member"];
    const memberDeps = new Set([...memberOnly, "parla_call_crypto", "zeroize"]);
    const strip = (f: string, own: string) => {
      const all = (toml(f).package as any[]).filter((p) => !memberOnly.includes(p.name));
      const ownEntry = all.find((p) => p.name === own);
      expect(ownEntry, own).toBeDefined();
      const bare = { ...ownEntry, name: "", dependencies: (ownEntry.dependencies ?? []).filter((d: string) => !memberDeps.has(d)) };
      return {
        rest: all.filter((p) => p !== ownEntry).map((p) => JSON.stringify(p)).sort(),
        own: JSON.stringify(bare),
      };
    };
    expect(strip(`${B}/Cargo.lock`, "parla_web_call")).toEqual(strip(`${A}/Cargo.lock`, "parla_guest_page"));
  });

  test("deny.toml is the same apart from comments and the advisory reasons' wording", () => {
    const norm = (f: string) => {
      const t = toml(f);
      t.advisories.ignore = t.advisories.ignore.map((i: any) => (typeof i === "string" ? i : i.id));
      return t;
    };
    expect(norm(`${B}/deny.toml`)).toEqual(norm(`${A}/deny.toml`));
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
    expect(web).toContain("pin serde_json 1.0.145 1.0.157");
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

  // A path package (no `source`) at the workspace version moves with every desktop release: the
  // config must bump its lock entry, or a release leaves the lock stale and `--locked` builds fail.
  const uncovered = (lockPath: string, version: string, files: any[]) =>
    ((Bun.TOML.parse(read(lockPath)) as any).package as any[])
      .filter((p) => !p.source && p.version === version)
      .map((p) => p.name as string)
      .filter((name) => !files.some((f) => f.path === `/${lockPath}` && f.jsonpath === `$.package[?(@.name.value == '${name}')].version`));

  test("every workspace-versioned path package in the call and guest page locks is bumped by the release config", () => {
    const version = toml("Cargo.toml").workspace.package.version as string;
    const files = JSON.parse(read("release-please-config.json")).packages["."]["extra-files"];
    for (const lock of ["apps/web/call/Cargo.lock", "apps/server/guest-page/Cargo.lock"]) {
      expect(uncovered(lock, version, files), lock).toEqual([]);
    }
  });

  test("the coverage check notices an entry the config lacks", () => {
    const version = toml("Cargo.toml").workspace.package.version as string;
    expect(uncovered("apps/web/call/Cargo.lock", version, [])).toEqual(expect.arrayContaining(["parla_protocol", "native_call_guest"]));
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
    const rev = pinned(read("scripts/web/build.sh"), "REV")!.replace(/#.*/, "");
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
    expect(existsSync(join(root, "apps/server/guest-page/smoke"))).toBe(false);
    const task = mise["server:guest-page-smoke"];
    expect(task.depends).toContain("web:build");
    const sh = read("scripts/server/guest-page-smoke.sh");
    expect(sh).toContain("apps/web/call/smoke");
    expect(sh).toContain("--features web-client");
    expect(sh).not.toContain("--features guest-page");
    expect(sh).not.toContain("playwright install");
    expect(read("apps/web/call/smoke/smoke.ts")).toContain("executablePath");
  });
  test("the interop task is gone (its example does not exist)", () => {
    expect(mise["server:guest-page-interop"]).toBeUndefined();
    expect(existsSync(join(root, "crates/providers/native/provider/examples/interop_member.rs"))).toBe(false);
    expect(read("scripts/server/guest-page-smoke.sh")).not.toContain("interop_member");
  });
  test("the smoke fails on a console error, a failed request and a policy violation", () => {
    const smoke = read("apps/web/call/smoke/smoke.ts");
    expect(smoke).toContain("securitypolicyviolation");
    expect(smoke).toContain("requestfailed");
    expect(smoke).toContain("no console error or failed request");
    expect(smoke).not.toContain("SMOKE_INTEROP");
  });
  test("both call pages name an icon, so no page asks for /favicon.ico", () => {
    for (const f of ["apps/web/call/web/index.html", "apps/server/guest-page/web/index.html"]) {
      expect(read(f)).toContain('<link rel="icon" href="data:,">');
    }
  });
  test("the server workflow watches the call module", () => {
    expect(read(".github/workflows/server.yml")).toContain('"apps/web/call/**"');
  });
});
