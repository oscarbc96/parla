// Covers the release:app task: which Rust targets it builds, in what order, and
// what it hands to lipo. The tasks run for real; cargo, lipo, ditto and git are
// shims first on PATH that log their argv and write the files the task expects
// next, so no Rust build happens here.
import { describe, expect, setDefaultTimeout, test } from "bun:test";
import { chmodSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// These spawn many shell processes; a busy machine can exceed the 5 s default.
setDefaultTimeout(60_000);

const root = join(import.meta.dir, "..");

function run(args: string[], opts: { env?: Record<string, string | undefined> } = {}) {
  const p = Bun.spawnSync(args, {
    cwd: root,
    stdout: "pipe",
    stderr: "pipe",
    env: { ...process.env, ...opts.env },
  });
  return {
    code: p.exitCode,
    stdout: new TextDecoder().decode(p.stdout),
    stderr: new TextDecoder().decode(p.stderr),
  };
}

function makeTemp(prefix: string) {
  return mkdtempSync(join(tmpdir(), prefix));
}

function writeExec(path: string, content: string) {
  writeFileSync(path, content);
  chmodSync(path, 0o755);
}

/** Quote a value for embedding in a generated /bin/sh shim. */
function sh(value: string) {
  return `'${value.replace(/'/g, "'\\''")}'`;
}

interface Shims {
  env: { PATH: string };
  log: string;
  /** Logged calls, one line per tool invocation, oldest first. */
  calls: () => string[];
}

/** Write executable shims for `defs`; each logs "<tool> <argv...>" then runs body. */
function fakeTools(dir: string, defs: Record<string, string>): Shims {
  const bin = join(dir, "bin");
  const log = join(dir, "tools.log");
  mkdirSync(bin, { recursive: true });
  for (const [name, body] of Object.entries(defs)) {
    writeExec(
      join(bin, name),
      `#!/bin/sh
LOG=${sh(log)}
printf '%s' ${sh(name)} >> "$LOG"
for a in "$@"; do printf ' %s' "$a" >> "$LOG"; done
printf '\\n' >> "$LOG"
${body}
`,
    );
  }
  return {
    env: { PATH: `${bin}:${process.env.PATH ?? ""}` },
    log,
    calls: () => (existsSync(log) ? readFileSync(log, "utf8").split("\n").filter(Boolean) : []),
  };
}

/**
 * A throwaway "repo root" the task discovers through the git shim, plus the
 * tool shims. Cargo writes the per-target binary, cargo packager writes the
 * bundle the task checks for, and lipo writes its output.
 */
function releaseTools(repo: string) {
  // The compiled icon catalog is committed; the task copies it into the app.
  mkdirSync(join(repo, "assets/icons/app"), { recursive: true });
  writeFileSync(join(repo, "assets/icons/app/Assets.car"), "car");
  // The call's Dock icon helper is assembled for real, from the repo's own files.
  mkdirSync(join(repo, "scripts"), { recursive: true });
  copyFileSync(join(root, "scripts/call-dock-bundle.sh"), join(repo, "scripts/call-dock-bundle.sh"));
  for (const d of ["assets/icons/call", "crates/desktop/call_dock/macos", "i18n"]) {
    cpSync(join(root, d), join(repo, d), { recursive: true });
  }
  return fakeTools(repo, {
    git: `printf '%s\\n' ${sh(repo)}\n`,
    cargo: `if [ "$1" = "build" ]; then
  target=
  prev=
  for a in "$@"; do
    [ "$prev" = "--target" ] && target=$a
    prev=$a
  done
  mkdir -p "target/$target/release"
  printf 'built %s\\n' "$target" > "target/$target/release/parla"
  printf 'helper %s\\n' "$target" > "target/$target/release/parla_call"
elif [ "$1" = "packager" ]; then
  mkdir -p target/release-assets/Parla.app/Contents/MacOS target/release-assets/Parla.app/Contents/Resources
  printf 'packaged\\n' > target/release-assets/Parla.app/Contents/MacOS/Parla
  printf '  <key>CFBundleShortVersionString</key>\\n  <string>1.2.3</string>\\n' > target/release-assets/Parla.app/Contents/Info.plist
fi
exit 0
`,
    lipo: `out=
prev=
for a in "$@"; do
  [ "$prev" = "-output" ] && out=$a
  prev=$a
done
mkdir -p "\${out%/*}"
: > "$out"
exit 0
`,
    ditto: "exit 0\n",
    // The task runs its notice step itself (not as a mise dependency), so
    // the per-arch release jobs can skip it.
    mise: "exit 0\n",
  });
}

/** The repo root and its tool shims, for one run of the task. */
function setup() {
  const dir = makeTemp("parla-release-app-");
  const repo = join(dir, "repo");
  mkdirSync(repo, { recursive: true });
  return { repo, tools: releaseTools(repo) };
}

/** Writes a per-arch binary as a `--binary` job (or its artifact) leaves it. */
function writeBinary(repo: string, target: string) {
  mkdirSync(join(repo, `target/${target}/release`), { recursive: true });
  writeFileSync(join(repo, `target/${target}/release/parla`), `built ${target}\n`);
  writeFileSync(join(repo, `target/${target}/release/parla_call`), `helper ${target}\n`);
}

describe("release app task", () => {
  test("defaults to the universal release: both targets, both binaries to lipo", () => {
    const dir = makeTemp("parla-release-app-");
    const repo = join(dir, "repo");
    mkdirSync(repo, { recursive: true });
    const tools = releaseTools(repo);
    const out = run([join(root, "mise-tasks/release/app")], { env: tools.env });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls.filter((l) => l.startsWith("cargo build "))).toEqual([
      "cargo build --release -p parla -p call_dock --target aarch64-apple-darwin",
      "cargo build --release -p parla -p call_dock --target x86_64-apple-darwin",
    ]);
    expect(calls.find((l) => l.startsWith("lipo -create "))).toBe(
      "lipo -create target/aarch64-apple-darwin/release/parla " +
        "target/x86_64-apple-darwin/release/parla " +
        "-output target/universal-apple-darwin/release/parla",
    );
    expect(existsSync(join(repo, "target/universal-apple-darwin/release/parla"))).toBe(true);
  });

  test("PARLA_RELEASE_TARGETS=aarch64-apple-darwin builds one target for the fast check", () => {
    const dir = makeTemp("parla-release-app-");
    const repo = join(dir, "repo");
    mkdirSync(repo, { recursive: true });
    const tools = releaseTools(repo);
    const out = run([join(root, "mise-tasks/release/app")], {
      env: { ...tools.env, PARLA_RELEASE_TARGETS: "aarch64-apple-darwin" },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls.filter((l) => l.startsWith("cargo build "))).toEqual([
      "cargo build --release -p parla -p call_dock --target aarch64-apple-darwin",
    ]);
    expect(calls.find((l) => l.startsWith("lipo -create "))).toBe(
      "lipo -create target/aarch64-apple-darwin/release/parla " +
        "-output target/universal-apple-darwin/release/parla",
    );
  });

  test("rejects an empty target list before building anything", () => {
    const dir = makeTemp("parla-release-app-");
    const repo = join(dir, "repo");
    mkdirSync(repo, { recursive: true });
    const tools = releaseTools(repo);
    const out = run([join(root, "mise-tasks/release/app")], {
      env: { ...tools.env, PARLA_RELEASE_TARGETS: "" },
    });
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("PARLA_RELEASE_TARGETS");
    expect(tools.calls().some((l) => l.startsWith("cargo "))).toBe(false);
  });

  test("copies the compiled Assets.car into the packaged app before zipping", () => {
    const dir = makeTemp("parla-release-app-");
    const repo = join(dir, "repo");
    const tools = releaseTools(repo);
    const out = run([join(root, "mise-tasks/release/app")], { env: tools.env });
    expect(out.code, out.stderr).toBe(0);
    const car = join(repo, "target/release-assets/Parla.app/Contents/Resources/Assets.car");
    expect(readFileSync(car, "utf8")).toBe("car");
  });

  test("puts the call's Dock icon helper in the app, with the app's version and its own icon", () => {
    const { repo, tools } = setup();
    const out = run([join(root, "mise-tasks/release/app")], { env: tools.env });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    const lipo = calls.indexOf(
      "lipo -create target/aarch64-apple-darwin/release/parla_call " +
        "target/x86_64-apple-darwin/release/parla_call " +
        "-output target/universal-apple-darwin/release/parla_call",
    );
    expect(lipo).toBeGreaterThanOrEqual(0);
    expect(lipo).toBeLessThan(calls.findIndex((l) => l.startsWith("ditto ")));
    const helper = join(repo, "target/release-assets/Parla.app/Contents/Helpers/Parla Call.app/Contents");
    expect(statSync(join(helper, "MacOS/parla_call")).mode & 0o111).not.toBe(0);
    const plist = readFileSync(join(helper, "Info.plist"), "utf8");
    expect(plist).toContain("<string>com.justparla.parla.call</string>");
    expect(plist.match(/<string>1\.2\.3<\/string>/g)).toHaveLength(2);
    expect(plist).not.toContain("@VERSION@");
    // It asks for nothing, so it can never cause a permission prompt.
    expect(plist).not.toContain("UsageDescription");
    for (const f of ["Assets.car", "ParlaCall.icns", "en.lproj", "es.lproj", "ca.lproj"]) {
      expect(existsSync(join(helper, "Resources", f)), f).toBe(true);
    }
  });

  test("--assemble fails naming a missing helper binary, before lipo", () => {
    const { repo, tools } = setup();
    writeBinary(repo, "aarch64-apple-darwin");
    rmSync(join(repo, "target/aarch64-apple-darwin/release/parla_call"));
    const out = run([join(root, "mise-tasks/release/app"), "--assemble"], {
      env: { ...tools.env, PARLA_RELEASE_TARGETS: "aarch64-apple-darwin" },
    });
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("target/aarch64-apple-darwin/release/parla_call");
    expect(tools.calls().some((l) => l.startsWith("lipo "))).toBe(false);
  });

  test("fails when the compiled Assets.car is missing", () => {
    const dir = makeTemp("parla-release-app-");
    const repo = join(dir, "repo");
    mkdirSync(repo, { recursive: true });
    const tools = releaseTools(repo);
    rmSync(join(repo, "assets/icons/app/Assets.car"));
    const out = run([join(root, "mise-tasks/release/app")], { env: tools.env });
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("Assets.car");
    expect(tools.calls().some((l) => l.startsWith("ditto "))).toBe(false);
  });

  test("renders the app icons before packaging when one is missing", () => {
    const dir = makeTemp("parla-release-app-");
    const repo = join(dir, "repo");
    mkdirSync(join(repo, "assets/icons/app"), { recursive: true });
    for (const px of [16, 32, 128, 256, 512]) {
      writeFileSync(join(repo, `assets/icons/app/icon-${px}.png`), "png");
    }
    const tools = releaseTools(repo);
    const out = run([join(root, "mise-tasks/release/app")], { env: tools.env });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    const render = calls.indexOf("cargo run -q -p parla --example app_icons");
    const packager = calls.findIndex((l) => l.startsWith("cargo packager "));
    expect(render).toBeGreaterThanOrEqual(0);
    expect(render).toBeLessThan(packager);
    expect(calls.filter((l) => l.startsWith("cargo run "))).toHaveLength(1);
  });

  test("does not render the app icons when every size is committed", () => {
    const dir = makeTemp("parla-release-app-");
    const repo = join(dir, "repo");
    mkdirSync(join(repo, "assets/icons/app"), { recursive: true });
    for (const px of ["16", "32", "64", "128", "256", "512", "512@2x"]) {
      writeFileSync(join(repo, `assets/icons/app/icon-${px}.png`), "png");
    }
    const tools = releaseTools(repo);
    const out = run([join(root, "mise-tasks/release/app")], { env: tools.env });
    expect(out.code, out.stderr).toBe(0);
    expect(tools.calls().some((l) => l.startsWith("cargo run "))).toBe(false);
  });

  test("builds the notice and no plugin packages: the app installs plugins from the signed index", () => {
    const { tools } = setup();
    const out = run([join(root, "mise-tasks/release/app")], { env: tools.env });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls).toContain("mise run release:notice");
    expect(calls).not.toContain("mise run client-plugins:package");
    expect(calls.some((l) => l.startsWith("cargo build "))).toBe(true);
  });

  test("--binary builds only the named targets: no lipo, notice, packaging or zip", () => {
    const { repo, tools } = setup();
    const out = run([join(root, "mise-tasks/release/app"), "--binary"], {
      env: { ...tools.env, PARLA_RELEASE_TARGETS: "x86_64-apple-darwin" },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls.filter((l) => l.startsWith("cargo build "))).toEqual([
      "cargo build --release -p parla -p call_dock --target x86_64-apple-darwin",
    ]);
    expect(calls).not.toContain("mise run client-plugins:package");
    for (const tool of ["lipo ", "ditto ", "cargo packager ", "mise run release:notice"]) {
      expect(calls.some((l) => l.startsWith(tool)), tool).toBe(false);
    }
    expect(existsSync(join(repo, "target/x86_64-apple-darwin/release/parla"))).toBe(true);
  });

  test("mise's forwarded -- before the mode is accepted", () => {
    const { tools } = setup();
    const out = run([join(root, "mise-tasks/release/app"), "--", "--binary"], {
      env: { ...tools.env, PARLA_RELEASE_TARGETS: "aarch64-apple-darwin" },
    });
    expect(out.code, out.stderr).toBe(0);
    expect(tools.calls().some((l) => l.startsWith("lipo "))).toBe(false);
  });

  test("--assemble builds the arm64, x86_64 and universal apps from the binaries already built, without compiling", () => {
    const { repo, tools } = setup();
    writeBinary(repo, "aarch64-apple-darwin");
    writeBinary(repo, "x86_64-apple-darwin");
    const out = run([join(root, "mise-tasks/release/app"), "--assemble"], { env: tools.env });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls.some((l) => l.startsWith("cargo build "))).toBe(false);
    expect(calls).not.toContain("mise run client-plugins:package");
    // The notice is rendered once for the three apps.
    expect(calls.filter((l) => l === "mise run release:notice")).toHaveLength(1);
    // One lipo per variant: each single-architecture app, then the fat one.
    expect(calls.filter((l) => l.startsWith("lipo -create ") && l.endsWith("/parla"))).toEqual([
      "lipo -create target/aarch64-apple-darwin/release/parla -output target/universal-apple-darwin/release/parla",
      "lipo -create target/x86_64-apple-darwin/release/parla -output target/universal-apple-darwin/release/parla",
      "lipo -create target/aarch64-apple-darwin/release/parla " +
        "target/x86_64-apple-darwin/release/parla " +
        "-output target/universal-apple-darwin/release/parla",
    ]);
    expect(calls.filter((l) => l.startsWith("cargo packager "))).toHaveLength(3);
    const zips = calls.filter((l) => l.startsWith("ditto -c "));
    expect(zips.map((l) => l.split(" ").pop())).toEqual([
      "target/release-assets/Parla-unsigned-arm64.zip",
      "target/release-assets/Parla-unsigned-x86_64.zip",
      "target/release-assets/Parla-unsigned-universal.zip",
    ]);
    // Each zip is made while its own app is in place, and none is left to
    // collide with the next variant.
    expect(existsSync(join(repo, "target/release-assets/Parla.app"))).toBe(false);
    // Artifacts drop the executable bit; the app's binary must keep it.
    const mode = statSync(join(repo, "target/universal-apple-darwin/release/parla")).mode;
    expect(mode & 0o111).not.toBe(0);
  });

  test("--assemble with one target builds only that architecture's app", () => {
    const { repo, tools } = setup();
    writeBinary(repo, "aarch64-apple-darwin");
    const out = run([join(root, "mise-tasks/release/app"), "--assemble"], {
      env: { ...tools.env, PARLA_RELEASE_TARGETS: "aarch64-apple-darwin" },
    });
    expect(out.code, out.stderr).toBe(0);
    const zips = tools.calls().filter((l) => l.startsWith("ditto -c "));
    expect(zips.map((l) => l.split(" ").pop())).toEqual(["target/release-assets/Parla-unsigned-arm64.zip"]);
  });

  test("--assemble fails naming a missing per-arch binary, before lipo", () => {
    const { repo, tools } = setup();
    writeBinary(repo, "aarch64-apple-darwin");
    const out = run([join(root, "mise-tasks/release/app"), "--assemble"], { env: tools.env });
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("target/x86_64-apple-darwin/release/parla");
    expect(tools.calls().some((l) => l.startsWith("lipo "))).toBe(false);
  });

  test("rejects an unknown argument", () => {
    const { tools } = setup();
    const out = run([join(root, "mise-tasks/release/app"), "--fat"], { env: tools.env });
    expect(out.code).toBe(2);
    expect(out.stderr).toContain("--fat");
    expect(tools.calls().some((l) => l.startsWith("cargo "))).toBe(false);
  });

  test("every packager icon fits an .icns slot, as cargo-packager requires", () => {
    // cargo-packager 0.11 reads density from the file name (`@2x` means 2) and
    // aborts with "No matching IconType" for a size the .icns format has no
    // slot for: v0.0.2's release failed on a plain 1024 px icon.
    const slots: Record<number, number[]> = { 1: [16, 32, 64, 128, 256, 512], 2: [32, 64, 256, 512, 1024] };
    const cargo = readFileSync(join(root, "apps/desktop/Cargo.toml"), "utf8");
    const icons = [...cargo.matchAll(/"\.\.\/\.\.\/(assets\/icons\/app\/[^"]+\.png)"/g)].map((m) => m[1]);
    expect(icons.length).toBeGreaterThan(0);
    for (const icon of icons) {
      const png = readFileSync(join(root, icon));
      const width = png.readUInt32BE(16);
      const density = /@2x\.png$/.test(icon) ? 2 : 1;
      expect(slots[density], `${icon}: ${width} px at density ${density}`).toContain(width);
    }
  });

  test("the packager lists every icon size the task checks", () => {
    const cargo = readFileSync(join(root, "apps/desktop/Cargo.toml"), "utf8");
    const task = readFileSync(join(root, "mise-tasks/release/app"), "utf8");
    // Only the packager's `icons` list: the deb and appimage `files` tables map the same PNGs to extra hicolor names.
    const icons = cargo.match(/^icons = \[([^\]]*)\]/m)?.[1] ?? "";
    const listed = [...icons.matchAll(/assets\/icons\/app\/icon-(\d+(?:@2x)?)\.png/g)].map((m) => m[1]);
    const checked = task.match(/for px in ([\d@x ]+); do/)?.[1].trim().split(" ");
    expect(listed).toEqual(["16", "32", "64", "128", "256", "512", "512@2x"]);
    expect(checked).toEqual(listed);
  });
});
