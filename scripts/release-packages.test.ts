// Covers the Linux and Windows release packages: the release:linux and
// release:windows tasks (run for real against shims of cargo, git and mise
// that log their argv and write the files the task expects next, so no Rust
// build happens), the packager config they rely on, and the release workflow
// jobs that run them.
import { describe, expect, setDefaultTimeout, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

setDefaultTimeout(60_000);

const root = join(import.meta.dir, "..");
const read = (path: string) => readFileSync(join(root, path), "utf8");

function sh(value: string) {
  return `'${value.replace(/'/g, "'\\''")}'`;
}

function run(args: string[], env: Record<string, string | undefined>) {
  const p = Bun.spawnSync(args, { cwd: root, stdout: "pipe", stderr: "pipe", env: { ...process.env, ...env } });
  return {
    code: p.exitCode,
    stdout: new TextDecoder().decode(p.stdout),
    stderr: new TextDecoder().decode(p.stderr),
  };
}

/**
 * A throwaway repo root (found through the git shim) with the committed icons,
 * and shims for git, cargo and mise. `cargo packager` writes
 * the file names cargo-packager 0.11.8 gives each format.
 */
function repoWithShims(opts: { icons?: boolean } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "parla-release-pkg-"));
  const repo = join(dir, "repo");
  const bin = join(dir, "bin");
  const log = join(dir, "tools.log");
  mkdirSync(join(repo, "assets/icons/app"), { recursive: true });
  mkdirSync(bin, { recursive: true });
  if (opts.icons !== false) {
    for (const px of ["16", "32", "64", "128", "256", "512", "512@2x"]) {
      writeFileSync(join(repo, `assets/icons/app/icon-${px}.png`), "png");
    }
    writeFileSync(join(repo, "assets/icons/app/icon.ico"), "ico");
  }
  const tools: Record<string, string> = {
    git: `printf '%s\\n' ${sh(repo)}\n`,
    mise: "exit 0\n",
    cargo: `if [ "$1" = "packager" ]; then
  out= formats= target= prev=
  for a in "$@"; do
    [ "$prev" = "--out-dir" ] && out=$a
    [ "$prev" = "--formats" ] && formats=$a
    [ "$prev" = "--target" ] && target=$a
    prev=$a
  done
  case $target in x86_64-*) deb=amd64 img=x86_64 win=x64 ;; *) deb=arm64 img=aarch64 win=arm64 ;; esac
  mkdir -p "$out"
  case ",$formats," in *,deb,*) : > "$out/parla_\${PARLA_RELEASE_VERSION}_$deb.deb" ;; esac
  case ",$formats," in *,appimage,*) : > "$out/parla_\${PARLA_RELEASE_VERSION}_$img.AppImage" ;; esac
  case ",$formats," in *,nsis,*) : > "$out/parla_\${PARLA_RELEASE_VERSION}_$win-setup.exe" ;; esac
fi
exit 0
`,
  };
  for (const [name, body] of Object.entries(tools)) {
    const path = join(bin, name);
    writeFileSync(
      path,
      `#!/bin/sh
printf '%s' ${sh(name)} >> ${sh(log)}
for a in "$@"; do printf ' %s' "$a" >> ${sh(log)}; done
printf '\\n' >> ${sh(log)}
${body}`,
    );
    chmodSync(path, 0o755);
  }
  return {
    repo,
    env: { PATH: `${bin}:${process.env.PATH ?? ""}`, PARLA_RELEASE_VERSION: "1.2.3" },
    calls: () => (existsSync(log) ? readFileSync(log, "utf8").split("\n").filter(Boolean) : []),
  };
}

describe("release:linux", () => {
  test("makes the cached AppRun executable for everyone so appimagetool accepts it", () => {
    // v0.0.4: cargo-packager cached AppRun as 0744 and appimagetool refused it.
    const t = repoWithShims();
    const home = join(t.repo, "..", "home");
    const apprun = join(home, ".cache/.cargo-packager/AppImage/AppRun-x86_64");
    const strict = `#!/bin/sh
printf 'cargo' >> "$LOG"; for a in "$@"; do printf ' %s' "$a" >> "$LOG"; done; printf '\\n' >> "$LOG"
if [ "$1" = "packager" ]; then
  f="$HOME/.cache/.cargo-packager/AppImage/AppRun-x86_64"
  if [ ! -f "$f" ]; then mkdir -p "\${f%/*}"; : > "$f"; chmod 744 "$f"; fi
  case $(ls -l "$f" | cut -c1-10) in -rwxr-xr-x) ;; *) echo "AppRun has mode 0744" >&2; exit 1 ;; esac
  out=; prev=; for a in "$@"; do [ "$prev" = "--out-dir" ] && out=$a; prev=$a; done
  mkdir -p "$out"; : > "$out/parla_\${PARLA_RELEASE_VERSION}_amd64.deb"; : > "$out/parla_\${PARLA_RELEASE_VERSION}_x86_64.AppImage"
fi
exit 0
`;
    const bin = t.env.PATH.split(":")[0];
    writeFileSync(join(bin, "cargo"), strict);
    chmodSync(join(bin, "cargo"), 0o755);
    const out = run(["sh", join(root, "mise-tasks/release/linux")], {
      ...t.env,
      HOME: home,
      XDG_CACHE_HOME: "",
      LOG: join(t.repo, "..", "cargo.log"),
    });
    expect(out.code, out.stderr).toBe(0);
    expect(statSync(apprun).mode & 0o777).toBe(0o755);
    expect(readFileSync(join(t.repo, "..", "cargo.log"), "utf8").match(/^cargo packager /gm)?.length).toBe(2);
  });

  test("builds the x86_64 binary, packages deb and AppImage, and names them by version and arch", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "mise-tasks/release/linux")], t.env);
    expect(out.code, out.stderr).toBe(0);
    const calls = t.calls();
    expect(calls.filter((l) => l.startsWith("cargo build "))).toEqual([
      "cargo build --release -p parla --target x86_64-unknown-linux-gnu",
    ]);
    expect(calls.find((l) => l.startsWith("cargo packager "))).toBe(
      "cargo packager -p parla --release --formats deb,appimage --target x86_64-unknown-linux-gnu " +
        `--out-dir ${t.repo}/target/release-assets`,
    );
    const build = calls.findIndex((l) => l.startsWith("cargo build "));
    const pack = calls.findIndex((l) => l.startsWith("cargo packager "));
    expect(build).toBeLessThan(pack);
    // Named like the macOS dmgs: Parla-<version>-<os>-<x86_64|arm64>.
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-linux-x86_64.deb"))).toBe(true);
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-linux-x86_64.AppImage"))).toBe(true);
    expect(calls.some((l) => l.startsWith("mise "))).toBe(false);
  });

  test("PARLA_LINUX_TARGET=aarch64 names the arm64 packages", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "mise-tasks/release/linux")], {
      ...t.env,
      PARLA_LINUX_TARGET: "aarch64-unknown-linux-gnu",
    });
    expect(out.code, out.stderr).toBe(0);
    expect(t.calls().filter((l) => l.startsWith("cargo build "))).toEqual([
      "cargo build --release -p parla --target aarch64-unknown-linux-gnu",
    ]);
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-linux-arm64.deb"))).toBe(true);
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-linux-arm64.AppImage"))).toBe(true);
  });

  test("rejects a target it has no package names for, before building", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "mise-tasks/release/linux")], { ...t.env, PARLA_LINUX_TARGET: "riscv64gc-unknown-linux-gnu" });
    expect(out.code).toBe(1);
    expect(t.calls().some((l) => l.startsWith("cargo "))).toBe(false);
  });

  test("packs no plugins: the app installs them from the signed plugin index", () => {
    for (const script of ["linux", "windows"]) {
      const t = repoWithShims();
      const out = run(["sh", join(root, "mise-tasks/release", script)], t.env);
      expect(out.code, out.stderr).toBe(0);
      expect(t.calls(), script).not.toContain("mise run client-plugins:package");
    }
  });

  test("renders the app icons when one is missing", () => {
    const t = repoWithShims({ icons: false });
    const out = run(["sh", join(root, "mise-tasks/release/linux")], t.env);
    expect(out.code, out.stderr).toBe(0);
    expect(t.calls()).toContain("cargo run -q -p parla --example app_icons");
  });
});

describe("release:windows", () => {
  test("builds the x64 binary, packages the NSIS installer and names it by version and arch", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "mise-tasks/release/windows")], t.env);
    expect(out.code, out.stderr).toBe(0);
    const calls = t.calls();
    expect(calls.filter((l) => l.startsWith("cargo build "))).toEqual([
      "cargo build --release -p parla --target x86_64-pc-windows-msvc",
    ]);
    expect(calls.find((l) => l.startsWith("cargo packager "))).toBe(
      `cargo packager -p parla --release --formats nsis --target x86_64-pc-windows-msvc --out-dir ${t.repo}/target/release-assets`,
    );
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-windows-x86_64-setup.exe"))).toBe(true);
    expect(calls.some((l) => l.startsWith("cargo run "))).toBe(false);
  });

  test("PARLA_WINDOWS_TARGET=aarch64 builds and names the arm64 installer", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "mise-tasks/release/windows")], {
      ...t.env,
      PARLA_WINDOWS_TARGET: "aarch64-pc-windows-msvc",
    });
    expect(out.code, out.stderr).toBe(0);
    expect(t.calls().filter((l) => l.startsWith("cargo build "))).toEqual([
      "cargo build --release -p parla --target aarch64-pc-windows-msvc",
    ]);
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-windows-arm64-setup.exe"))).toBe(true);
  });

  test("rejects a target it has no installer name for, before building", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "mise-tasks/release/windows")], { ...t.env, PARLA_WINDOWS_TARGET: "i686-pc-windows-msvc" });
    expect(out.code).toBe(1);
    expect(t.calls().some((l) => l.startsWith("cargo "))).toBe(false);
  });

  test("renders the icons when icon.ico is missing (the installer and exe icon)", () => {
    const t = repoWithShims({ icons: false });
    const out = run(["sh", join(root, "mise-tasks/release/windows")], t.env);
    expect(out.code, out.stderr).toBe(0);
    const calls = t.calls();
    const render = calls.indexOf("cargo run -q -p parla --example app_icons");
    expect(render).toBeGreaterThanOrEqual(0);
    expect(render).toBeLessThan(calls.findIndex((l) => l.startsWith("cargo build ")));
  });
});

describe("packager formats", () => {
  test("every format in the packager config is built by exactly one release task", () => {
    const cargo = read("apps/desktop/Cargo.toml");
    const formats = JSON.parse(cargo.match(/^formats = (\[.*\])$/m)![1]) as string[];
    const passed = ["mise-tasks/release/app", "mise-tasks/release/linux", "mise-tasks/release/windows"].flatMap((task) =>
      [...read(task).matchAll(/cargo packager .*--formats ([a-z,]+)/g)].flatMap((m) =>
        m[1].split(","),
      ),
    );
    expect(passed.sort()).toEqual([...formats].sort());
  });
});

describe("platform release tasks", () => {
  test("release:linux and release:windows are file tasks that depend on release:notice", () => {
    for (const n of ["linux", "windows"]) {
      const f = read(`mise-tasks/release/${n}`);
      expect(f).toContain('#MISE depends=["release:notice"]');
      expect(read("mise.toml")).not.toContain(`[tasks."release:${n}"]`);
    }
  });
});

describe("windows build environment", () => {
  test("every Windows Rust job configures the vendored OpenSSL with Strawberry Perl", () => {
    // v0.0.4: openssl-src ran Git for Windows' Perl and failed in Params/Check.pm.
    // The setup action sets it for every Windows job with a Rust build.
    const action = read(".github/actions/setup/action.yml");
    const win = action.slice(action.indexOf("- name: Windows settings"));
    expect(win.slice(0, win.indexOf("\n    - name:", 10))).toContain(
      "OPENSSL_SRC_PERL=C:\\Strawberry\\perl\\bin\\perl.exe",
    );
    const wf = read(".github/workflows/release-build.yml");
    expect(wf.slice(wf.indexOf("\n  windows-build:\n"))).toContain("uses: ./.github/actions/setup");
  });
});

describe("release workflow", () => {
  const wf = read(".github/workflows/release-build.yml");
  const TAG = "startsWith(github.ref, 'refs/tags/desktop-v')";
  const NOT_TAG = "${{ !startsWith(github.ref, 'refs/tags/desktop-v') }}";
  /** The text of one job, from its key to the next top-level job key. */
  const job = (name: string) => {
    const m = wf.match(new RegExp(`\\n  ${name}:\\n([\\s\\S]*?)(?=\\n  [a-z-]+:\\n|$)`));
    expect(m, `job ${name}`).not.toBeNull();
    return m![1];
  };

  const jobs = (Bun.YAML.parse(wf) as any).jobs;

  test("exactly one release target uses a Cargo cache: macOS arm64, which a tag restores and main saves", () => {
    // The quota is 10 GB: six per-target entries (about 9 GB) would evict the mobile entries.
    const targets: Record<string, string[]> = {
      "macos-build": ["aarch64-apple-darwin", "x86_64-apple-darwin"],
      "linux-build": jobs["linux-build"].strategy.matrix.include.map((m: any) => m.target),
      "windows-build": jobs["windows-build"].strategy.matrix.include.map((m: any) => m.target),
    };
    const cached: string[] = [];
    for (const [name, list] of Object.entries(targets)) {
      const setup = jobs[name].steps.find((s: any) => s.uses === "./.github/actions/setup");
      const flag = setup.with["rust-cache"];
      for (const target of list) {
        const m = typeof flag === "string" ? flag.match(/^\$\{\{ matrix\.target == '([^']+)' \}\}$/) : null;
        const on = m ? m[1] === target : flag === undefined || flag === true || flag === "true";
        if (on) cached.push(target);
      }
    }
    expect(cached).toEqual(["aarch64-apple-darwin"]);
    const mac = jobs["macos-build"].steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(mac.with["rust-cache-key"]).toBe("release-${{ matrix.target }}");
  });

  test("linux-build builds x86_64 and arm64 on native Ubuntu runners, each with its own artifact and no Cargo cache", () => {
    const j = jobs["linux-build"];
    expect(j.name).toBe("linux-build-${{ matrix.arch }}");
    expect(j.strategy["fail-fast"]).toBe(false);
    expect(j.strategy.matrix.include).toEqual([
      { arch: "x86_64", target: "x86_64-unknown-linux-gnu", runner: "ubuntu-24.04" },
      { arch: "arm64", target: "aarch64-unknown-linux-gnu", runner: "ubuntu-24.04-arm" },
    ]);
    expect(j["runs-on"]).toBe("${{ matrix.runner }}");
    const setup = j.steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(setup.with["rust-cache"]).toBe("false");
    const build = j.steps.find((s: any) => /release:linux/.test(s.run ?? ""));
    expect(build.run).toBe("mise run release:linux");
    expect(build.env.PARLA_LINUX_TARGET).toBe("${{ matrix.target }}");
    expect(build.env.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY).toBe("${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
    const sbom = j.steps.find((s: any) => /release:sbom/.test(s.run ?? ""));
    expect(sbom.env.PARLA_SBOM_TARGET).toBe("${{ matrix.target }}");
    const up = j.steps.find((s: any) => (s.uses ?? "").startsWith("actions/upload-artifact"));
    expect(up.with.name).toBe("release-linux-${{ matrix.arch }}");
    expect(up.with["if-no-files-found"]).toBe("error");
    expect(up.with.path.trim().split("\n")).toEqual([
      "target/release-assets/Parla-*-linux-${{ matrix.arch }}.deb",
      "target/release-assets/Parla-*-linux-${{ matrix.arch }}.AppImage",
      "target/release-assets/Parla-*-${{ matrix.target }}.cdx.json",
    ]);
    // Plugins are not built into the app; only the tag checks come first.
    expect(j.needs).toBe("preflight");
    expect(JSON.stringify(j)).not.toContain("release-client-plugins");
  });

  test("linux-build adds swap on arm64, before the build: its fat LTO link does not fit in the runner's memory", () => {
    const steps = jobs["linux-build"].steps;
    const swap = steps.findIndex((s: any) => s.name === "Add swap");
    expect(swap).toBeGreaterThan(-1);
    expect(swap).toBeLessThan(steps.findIndex((s: any) => /release:linux/.test(s.run ?? "")));
    expect(steps[swap].if).toBe("matrix.arch == 'arm64'");
    expect(steps[swap].run).toContain("sudo swapon");
  });

  test("a release that skipped a platform is published, then its run fails and names what is missing", () => {
    expect(jobs.publish.outputs).toEqual({ skipped: "${{ steps.platforms.outputs.skipped }}" });
    const j = jobs["all-platforms"];
    expect(j.needs).toBe("publish");
    expect(j.permissions).toEqual({});
    expect(j.steps.length).toBe(1);
    const run = (skipped: string) => {
      expect(j.steps[0].env).toEqual({ SKIPPED: "${{ needs.publish.outputs.skipped }}" });
      const p = Bun.spawnSync(["bash", "-eo", "pipefail", "-c", j.steps[0].run], {
        stdout: "pipe",
        env: { ...process.env, SKIPPED: skipped },
      });
      return { code: p.exitCode, out: new TextDecoder().decode(p.stdout) };
    };
    expect(run("").code).toBe(0);
    const bad = run(" linux-arm64");
    expect(bad.code).toBe(1);
    expect(bad.out).toContain("::error::");
    expect(bad.out).toContain("linux-arm64");
  });

  test("windows-build builds x86_64 and arm64 on native Windows runners, each with its own artifact and no Cargo cache", () => {
    const j = jobs["windows-build"];
    expect(j.name).toBe("windows-build-${{ matrix.arch }}");
    expect(j.strategy["fail-fast"]).toBe(false);
    expect(j.strategy.matrix.include).toEqual([
      { arch: "x86_64", target: "x86_64-pc-windows-msvc", runner: "windows-2025" },
      { arch: "arm64", target: "aarch64-pc-windows-msvc", runner: "windows-11-arm" },
    ]);
    expect(j["runs-on"]).toBe("${{ matrix.runner }}");
    const setup = j.steps.find((s: any) => s.uses === "./.github/actions/setup");
    expect(setup.with["rust-cache"]).toBe("false");
    const build = j.steps.find((s: any) => /release:windows/.test(s.run ?? ""));
    expect(build.run).toBe("mise run release:windows");
    expect(build.env.PARLA_WINDOWS_TARGET).toBe("${{ matrix.target }}");
    expect(build.env.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY).toBe("${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
    const sbom = j.steps.find((s: any) => /release:sbom/.test(s.run ?? ""));
    expect(sbom.env.PARLA_SBOM_TARGET).toBe("${{ matrix.target }}");
    const up = j.steps.find((s: any) => (s.uses ?? "").startsWith("actions/upload-artifact"));
    expect(up.with.name).toBe("release-windows-${{ matrix.arch }}");
    expect(up.with["if-no-files-found"]).toBe("error");
    expect(up.with.path.trim().split("\n")).toEqual([
      "target/release-assets/Parla-*-windows-${{ matrix.arch }}-setup.exe",
      "target/release-assets/Parla-*-${{ matrix.target }}.cdx.json",
    ]);
    expect(j.needs).toBe("preflight");
  });

  test("a desktop tag build fails early when the plugin index public key is empty", () => {
    // Without the key the app could never verify the plugin index, so a
    // release would ship with no way to install official plugins. Checked once,
    // in preflight, which every build job needs: a bad tag never starts a
    // macOS or Windows runner.
    const jobs = (Bun.YAML.parse(wf) as any).jobs;
    const steps = jobs.preflight.steps as any[];
    expect(jobs.preflight["runs-on"]).toBe("ubuntu-latest");
    const guard = steps.findIndex((s) => s.name === "Require the plugin index key");
    expect(guard).toBeGreaterThan(-1);
    const step = steps[guard];
    expect(step.if).toBe("startsWith(github.ref, 'refs/tags/desktop-v')");
    expect(step.env.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY).toBe("${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
    expect(step.run).toContain('[ -z "${PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY:-}" ]');
    const empty = Bun.spawnSync(["bash", "-c", step.run], { env: { PATH: process.env.PATH ?? "" } });
    expect(empty.exitCode).not.toBe(0);
    const set = Bun.spawnSync(["bash", "-c", step.run], {
      env: { PATH: process.env.PATH ?? "", PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: "RWQkey" },
    });
    expect(set.exitCode).toBe(0);
    // One copy only: no build job repeats the check.
    for (const name of ["macos-build", "linux-build", "windows-build"]) {
      expect(jobs[name].steps.some((s: any) => s.name === "Require the plugin index key"), name).toBe(false);
      expect(jobs[name].needs, name).toBe("preflight");
    }
    expect(wf.match(/name: Require the plugin index key/g)).toHaveLength(1);
  });

  describe("parallel macOS build", () => {
    const jobs = (Bun.YAML.parse(wf) as any).jobs;
    const uses = (j: any, action: string) => j.steps.filter((s: any) => (s.uses ?? "").startsWith(action));
    const download = (j: any, name: string) =>
      uses(j, "actions/download-artifact").find((s: any) => s.with.name === name);

    test("no plugin packages are built or downloaded; the release is checked before compiling", () => {
      expect(jobs.plugins).toBeUndefined();
      for (const name of ["macos-build", "linux-build", "windows-build", "publish"]) {
        expect(download(jobs[name], "release-client-plugins"), name).toBeUndefined();
        expect(JSON.stringify(jobs[name]), name).not.toContain("PARLA_PREBUILT_CLIENT_PLUGINS");
      }
      // The version check runs once, in preflight (Rust is installed there for
      // cargo metadata but nothing compiles). i18n:check compiles the catalog
      // test, so it stays in macos-build, before the build.
      const at = (steps: any[], re: RegExp) => steps.findIndex((s: any) => re.test(s.run ?? ""));
      const pre = jobs.preflight.steps;
      expect(at(pre, /release:version-check/)).toBeGreaterThanOrEqual(0);
      expect(pre.find((s: any) => /release:version-check/.test(s.run ?? "")).if).toBe(TAG);
      expect(JSON.stringify(jobs.preflight)).not.toContain("i18n:check");
      const steps = jobs["macos-build"].steps;
      expect(at(steps, /release:version-check/)).toBe(-1);
      expect(at(steps, /i18n:check/)).toBeGreaterThanOrEqual(0);
      expect(at(steps, /i18n:check/)).toBeLessThan(at(steps, /release:app/));
    });

    test("each architecture compiles on its own runner with its own Cargo cache", () => {
      const b = jobs["macos-build"];
      // The matrix comes from the preflight scope: both architectures in a full run, arm64 alone in a pull request.
      const [full, reduced] = (b.strategy.matrix.include as string).match(/'(\[[^']*\])'/g)!.map((x) => JSON.parse(x.slice(1, -1)));
      expect(full.map((m: any) => [m.arch, m.target])).toEqual([["arm64", "aarch64-apple-darwin"], ["x86_64", "x86_64-apple-darwin"]]);
      expect(reduced.map((m: any) => m.arch)).toEqual(["arm64"]);
      const setup = b.steps.find((s: any) => s.uses === "./.github/actions/setup");
      expect(setup.with["rust-cache-key"]).toContain("${{ matrix.target }}");
      const build = b.steps.find((s: any) => /release:app/.test(s.run ?? ""));
      expect(build.run).toBe("mise run release:app -- --binary");
      expect(build.env.PARLA_RELEASE_TARGETS).toBe("${{ matrix.target }}");
      expect(build.env.PARLA_UPDATE_PUBLIC_KEY).toBe("${{ vars.PARLA_UPDATE_PUBLIC_KEY }}");
      expect(build.env.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY).toBe("${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
      const up = uses(b, "actions/upload-artifact");
      expect(up.map((s: any) => s.with.name)).toEqual(["release-binary-${{ matrix.target }}"]);
      expect(up[0].with.path.trim().split("\n")).toEqual([
        "target/${{ matrix.target }}/release/parla",
        "target/${{ matrix.target }}/release/parla_call",
      ]);
    });

    test("macos-bundle packages the arm64, x86_64 and universal apps, one artifact each, for the signing jobs", () => {
      const j = jobs["macos-bundle"];
      expect(j.needs).toEqual(["preflight", "macos-build"]);
      for (const t of ["aarch64-apple-darwin", "x86_64-apple-darwin"]) {
        expect(download(j, `release-binary-${t}`)?.with.path, t).toBe(`target/${t}/release`);
      }
      const assemble = j.steps.find((s: any) => /release:app/.test(s.run ?? ""));
      expect(assemble.run).toBe("mise run release:app -- --assemble");
      expect(assemble.env?.PARLA_RELEASE_TARGETS ?? "aarch64-apple-darwin x86_64-apple-darwin").toBe(
        "aarch64-apple-darwin x86_64-apple-darwin",
      );
      const names = uses(j, "actions/upload-artifact").map((s: any) => s.with.name);
      expect(names).toEqual([
        "release-app-arm64",
        "release-app-x86_64",
        "release-app-universal",
        "release-sbom",
      ]);
      expect(jobs["macos-package"].needs).toEqual(["preflight", "macos-bundle"]);
      expect(jobs["macos-sign"]).toBeUndefined();
      expect(jobs["macos-unsigned"]).toBeUndefined();
    });

    test("macos-package runs one job per variant, each with its own app, dmg and artifact", () => {
      const j = jobs["macos-package"];
      expect(j.name).toBe("macos-package-${{ matrix.variant }}");
      const [full, reduced] = (j.strategy.matrix.variant as string).match(/'(\[[^']*\])'/g)!.map((x) => JSON.parse(x.slice(1, -1)));
      expect(full).toEqual(["arm64", "x86_64", "universal"]);
      expect(reduced).toEqual(["arm64"]);
      expect(j.env.VARIANT).toBe("${{ matrix.variant }}");
      expect(download(j, "release-app-${{ matrix.variant }}")?.with.path).toBe("target/release-assets");
      const text = JSON.stringify(j.steps);
      expect(text).toContain("Parla-unsigned-${VARIANT}.zip");
      expect(text).not.toContain("macos-universal");
      const dmg = j.steps.filter((s: any) => /release:dmg/.test(s.run ?? ""));
      expect(dmg.length).toBe(1);
      expect(dmg[0].run).toContain('--variant "$VARIANT"');
      expect(dmg[0].if).toBeUndefined();
      for (const step of ["Notarize dmg", "Sign update", "Verify"]) {
        const run = j.steps.find((x: any) => x.name === step).run;
        expect(run, step).toContain("Parla-${VERSION}-macos-${VARIANT}.dmg");
      }
      const up = uses(j, "actions/upload-artifact");
      expect(up.map((u: any) => u.with.name)).toEqual([
        "release-signed-${{ matrix.variant }}",
        "release-unsigned-dmg-${{ matrix.variant }}",
      ]);
      expect(up[0].with.path).toContain("Parla-*-macos-${{ matrix.variant }}.dmg.minisig");
      expect(up[0].if).toBe(TAG);
      expect(up[1].with.path).toBe("target/release-assets/Parla-*-macos-${{ matrix.variant }}.dmg");
      expect(up[1].if).toBe(NOT_TAG);
    });

    test("macos-package signs, notarizes and update-signs only on desktop-v tags, in the release-desktop environment", () => {
      const j = jobs["macos-package"];
      expect(j.if).toBeUndefined();
      expect(j.environment).toBe("${{ startsWith(github.ref, 'refs/tags/desktop-v') && 'release-desktop' || '' }}");
      const step = (name: string) => {
        const s = j.steps.find((x: any) => x.name === name);
        expect(s, name).toBeDefined();
        return s;
      };
      for (const name of [
        "Signing mode",
        "Create signing keychain",
        "Notarize app",
        "Notarize dmg",
        "Sign update",
      ]) {
        expect(step(name).if, name).toBe(TAG);
      }
      expect(step("Create throwaway self-signed certificate").if).toBe(NOT_TAG);
      expect(step("Create throwaway signing keychain").if).toBe(NOT_TAG);
      // Every step that reads a secret runs on a tag only.
      for (const s of j.steps) {
        if (JSON.stringify(s).includes("secrets.")) expect(s.if, s.name).toBe(TAG);
      }
      for (const name of ["Signing arguments", "Sign app", "Create dmg", "Verify", "Cleanup signing material"]) {
        expect(step(name).if ?? "", name).not.toContain("refs/tags");
      }
      expect(step("Signing arguments").env.PARLA_SIGNING_MODE).toBe("${{ steps.mode.outputs.mode || 'self-signed' }}");
    });

    test("publish downloads all three signed variants and ships no plugin packages", () => {
      const d = uses(jobs.publish, "actions/download-artifact").find((s: any) => s.with.pattern);
      expect(d.with.pattern).toBe("release-signed-*");
      expect(d.with["merge-multiple"]).toBe(true);
      expect(d.with.path).toBe("target/release-assets");
      const up = jobs.publish.steps.find((s: any) => s.name === "Upload release assets").run;
      expect(up).not.toContain("parlaclientplugin");
    });
  });

  /** The `run:` script of a step of `jobName`, dedented. */
  const stepScript = (jobName: string, step: string) => {
    const j = job(jobName);
    const from = j.indexOf(`- name: ${step}\n`);
    expect(from, `step ${step}`).toBeGreaterThanOrEqual(0);
    const rest = j.slice(from);
    const next = rest.indexOf("\n      - name: ", 1);
    const body = next < 0 ? rest : rest.slice(0, next);
    const run = body.slice(body.indexOf("run: |\n") + "run: |\n".length);
    return run
      .split("\n")
      .map((l) => l.replace(/^ {10}/, ""))
      .join("\n");
  };

  describe("package-sign", () => {
    const j = jobs["package-sign"] ?? { steps: [] };
    const uses = (job: any, action: string) => job.steps.filter((s: any) => (s.uses ?? "").startsWith(action));
    const step = (name: string) => {
      const s = j.steps.find((x: any) => x.name === name);
      expect(s, name).toBeDefined();
      return s;
    };

    test("signs the Linux and Windows packages on ubuntu once both builds finish, in release-desktop only on a tag", () => {
      expect(j.needs).toEqual(["preflight", "linux-build", "windows-build"]);
      // A failed Linux or Windows build still signs the rest; a failed preflight or a cancelled run signs nothing and requests no environment.
      expect(j.if).toBe("${{ !cancelled() && needs.preflight.result == 'success' && needs.preflight.outputs.full == 'true' }}");
      expect(j["runs-on"]).toBe("ubuntu-latest");
      expect(j.permissions).toEqual({ contents: "read" });
      expect(j.environment).toBe("${{ startsWith(github.ref, 'refs/tags/desktop-v') && 'release-desktop' || '' }}");
      for (const pattern of ["release-linux-*", "release-windows-*"]) {
        const d = uses(j, "actions/download-artifact").find((s: any) => s.with.pattern === pattern);
        expect(d, pattern).toBeDefined();
        expect(d["continue-on-error"], pattern).toBe(true);
        expect(d.with["merge-multiple"], pattern).toBe(true);
        expect(d.with.path, pattern).toBe("target/release-assets");
      }
      const setup = uses(j, "jdx/mise-action")[0];
      expect(setup.with.install_args).toBe("aqua:jedisct1/minisign");
    });

    test("the build jobs stay secret-free and outside any environment (they run on pull requests)", () => {
      for (const name of ["linux-build", "windows-build"]) {
        expect(jobs[name].environment, name).toBeUndefined();
        expect(JSON.stringify(jobs[name]), name).not.toContain("secrets.");
      }
    });

    test("the update key is read on a tag only; elsewhere a throwaway key signs", () => {
      for (const s of j.steps) {
        if (JSON.stringify(s).includes("secrets.")) expect(s.if, s.name).toBe(TAG);
      }
      const real = step("Sign packages");
      expect(real.if).toBe(TAG);
      expect(real.env.PARLA_UPDATE_SECRET_KEY).toBe("${{ secrets.PARLA_UPDATE_SECRET_KEY }}");
      expect(real.env.PARLA_UPDATE_PUBLIC_KEY).toBe("${{ vars.PARLA_UPDATE_PUBLIC_KEY }}");
      expect(real.run).toBe('mise run release:package-sign -- target/release-assets "$VERSION"');
      const throwaway = step("Sign packages with a throwaway key");
      expect(throwaway.if).toBe(NOT_TAG);
      expect(JSON.stringify(throwaway)).not.toContain("secrets.");
      expect(throwaway.run).toContain("minisign -G -E -W");
      expect(throwaway.run).toContain("trap");
      expect(throwaway.run).toContain("mise run release:package-sign -- target/release-assets");
      const up = uses(j, "actions/upload-artifact");
      expect(up.map((u: any) => u.with.name)).toEqual(["release-package-signatures"]);
      expect(up[0].if).toBe(TAG);
      expect(up[0].with.path).toBe("target/release-assets/*.minisig");
    });

    test("the throwaway step signs every package and leaves no key behind", () => {
      const dir = mkdtempSync(join(tmpdir(), "parla-throwaway-sign-"));
      const assets = join(dir, "target/release-assets");
      mkdirSync(assets, { recursive: true });
      const names = ["Parla-0.0.7-linux-x86_64.deb", "Parla-0.0.7-linux-x86_64.AppImage", "Parla-0.0.7-windows-arm64-setup.exe"];
      for (const f of names) writeFileSync(join(assets, f), f);
      const bin = join(dir, "bin");
      mkdirSync(bin);
      // `mise run release:<task> -- args` runs the task file directly.
      writeFileSync(join(bin, "mise"), `#!/bin/sh\nshift\ntask=$1\nshift\nexec sh ${sh(root)}/mise-tasks/release/\${task#release:} "$@"\n`);
      chmodSync(join(bin, "mise"), 0o755);
      const runnerTemp = join(dir, "runner");
      mkdirSync(runnerTemp);
      const script = join(dir, "step.sh");
      writeFileSync(script, stepScript("package-sign", "Sign packages with a throwaway key"));
      const p = Bun.spawnSync(["bash", "-eo", "pipefail", script], {
        cwd: dir,
        stdout: "pipe",
        stderr: "pipe",
        env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, RUNNER_TEMP: runnerTemp, TMPDIR: runnerTemp },
      });
      const err = new TextDecoder().decode(p.stderr);
      expect(p.exitCode, err).toBe(0);
      for (const f of names) {
        expect(readFileSync(join(assets, `${f}.minisig`), "utf8"), f).toContain(`trusted comment: parla 0.0.7 ${f}\n`);
      }
      expect(readdirSync(runnerTemp)).toEqual([]);
    });
  });

  test("a Linux or Windows failure never blocks the macOS release", () => {
    expect(job("linux-build")).toContain("continue-on-error: true");
    expect(job("windows-build")).toContain("continue-on-error: true");
    const p = job("publish");
    expect(p).toMatch(/needs: \[macos-package, linux-build, windows-build, package-sign\]/);
    // Runs once the others finish, whatever their result, if macOS signed.
    expect(p).toContain(
      "if: ${{ always() && startsWith(github.ref, 'refs/tags/desktop-v') && needs.macos-package.result == 'success' }}",
    );
    for (const step of ["Download Linux packages", "Download Windows installers", "Download package signatures"]) {
      const at = p.indexOf(`- name: ${step}`);
      expect(p.slice(at, p.indexOf("uses:", at)), step).toContain("continue-on-error: true");
    }
    // Every architecture's artifact, into one directory.
    const downloads = jobs.publish.steps.filter((s: any) => (s.uses ?? "").startsWith("actions/download-artifact"));
    for (const pattern of ["release-linux-*", "release-windows-*"]) {
      const d = downloads.find((s: any) => s.with.pattern === pattern);
      expect(d, pattern).toBeDefined();
      expect(d.with["merge-multiple"], pattern).toBe(true);
      expect(d.with.path, pattern).toBe("target/release-assets");
    }
    // The three macOS dmgs (and their update signatures) and the SBOM are
    // always checksummed and uploaded; the other platforms come only from the
    // list of packages that exist.
    for (const step of ["Generate checksums", "Upload release assets"]) {
      const script = stepScript("publish", step);
      expect(script, step).toContain("for variant in arm64 x86_64 universal; do");
      expect(script, step).toContain('dmg="target/release-assets/Parla-${VERSION}-macos-${variant}.dmg"');
      expect(script, step).toContain('"$dmg.minisig"');
      expect(script, step).toContain('sbom="target/release-assets/Parla-${VERSION}.cdx.json"');
      expect(script, step).toContain('done < "$RUNNER_TEMP/platform-assets"');
      expect(script, step).not.toContain("linux-x86_64.deb");
    }
    expect(p).toContain("subject-path: ${{ steps.platforms.outputs.subjects }}");
  });

  /** Runs the publish job's "Platform packages" step with `present` files. */
  function platformStep(present: string[]) {
    const dir = mkdtempSync(join(tmpdir(), "parla-platforms-"));
    mkdirSync(join(dir, "target/release-assets"), { recursive: true });
    for (const f of present) writeFileSync(join(dir, "target/release-assets", f), "x");
    const out = join(dir, "output");
    const summary = join(dir, "summary");
    const script = join(dir, "step.sh");
    writeFileSync(script, stepScript("publish", "Platform packages"));
    const p = Bun.spawnSync(["bash", "-eo", "pipefail", script], {
      cwd: dir,
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, VERSION: "1.2.3", RUNNER_TEMP: dir, GITHUB_OUTPUT: out, GITHUB_STEP_SUMMARY: summary },
    });
    expect(p.exitCode, new TextDecoder().decode(p.stderr)).toBe(0);
    return {
      assets: readFileSync(join(dir, "platform-assets"), "utf8").split("\n").filter(Boolean),
      output: readFileSync(out, "utf8"),
      summary: existsSync(summary) ? readFileSync(summary, "utf8") : "",
    };
  }

  const linuxFiles = (arch: string, target: string) => [
    `Parla-1.2.3-linux-${arch}.deb`,
    `Parla-1.2.3-linux-${arch}.AppImage`,
    `Parla-1.2.3-${target}.cdx.json`,
  ];
  const windowsFiles = (arch: string, target: string) => [
    `Parla-1.2.3-windows-${arch}-setup.exe`,
    `Parla-1.2.3-${target}.cdx.json`,
  ];
  const linuxX64 = linuxFiles("x86_64", "x86_64-unknown-linux-gnu");
  const linuxArm = linuxFiles("arm64", "aarch64-unknown-linux-gnu");
  const windowsX64 = windowsFiles("x86_64", "x86_64-pc-windows-msvc");
  const windowsArm = windowsFiles("arm64", "aarch64-pc-windows-msvc");
  const macSubjects =
    "target/release-assets/Parla-1.2.3-macos-arm64.dmg\n" +
    "target/release-assets/Parla-1.2.3-macos-x86_64.dmg\n" +
    "target/release-assets/Parla-1.2.3-macos-universal.dmg\n";

  /** The update signatures package-sign writes for the packages in `files`. */
  const sigsOf = (files: string[]) => files.filter((f) => !f.endsWith(".cdx.json")).map((f) => `${f}.minisig`);

  test("with every package built, publish lists, attests and reports them all", () => {
    const all = [...linuxX64, ...linuxArm, ...windowsX64, ...windowsArm];
    const r = platformStep([...all, ...sigsOf(all)]);
    // Each platform's files, then its packages' signatures.
    const expected = [linuxX64, linuxArm, windowsX64, windowsArm].flatMap((p) => [...p, ...sigsOf(p)]);
    expect(r.assets).toEqual(expected.map((f) => `target/release-assets/${f}`));
    expect(r.output).toBe(
      "subjects<<EOF\n" +
        macSubjects +
        "target/release-assets/Parla-1.2.3-linux-x86_64.deb\n" +
        "target/release-assets/Parla-1.2.3-linux-x86_64.AppImage\n" +
        "target/release-assets/Parla-1.2.3-linux-arm64.deb\n" +
        "target/release-assets/Parla-1.2.3-linux-arm64.AppImage\n" +
        "target/release-assets/Parla-1.2.3-windows-x86_64-setup.exe\n" +
        "target/release-assets/Parla-1.2.3-windows-arm64-setup.exe\n" +
        "EOF\nskipped=\n",
    );
    expect(r.summary).toBe(
      "- linux-x86_64: published\n- linux-arm64: published\n- windows-x86_64: published\n- windows-arm64: published\n",
    );
  });

  test("a failed platform is skipped and named in the summary; macOS is still attested", () => {
    const r = platformStep([...linuxX64, ...linuxArm]);
    expect(r.assets).toEqual([...linuxX64, ...linuxArm].map((f) => `target/release-assets/${f}`));
    for (const v of ["arm64", "x86_64", "universal"]) expect(r.output).toContain(`Parla-1.2.3-macos-${v}.dmg`);
    expect(r.output.slice(0, r.output.indexOf("\nEOF\n"))).not.toContain("windows");
    expect(r.output).toContain("\nskipped= windows-x86_64 windows-arm64\n");
    expect(r.summary).toContain("- linux-x86_64: published");
    expect(r.summary).toMatch(/- windows-x86_64: skipped \(missing: .*windows-x86_64-setup\.exe/);
    expect(r.summary).toMatch(/- windows-arm64: skipped \(missing: .*windows-arm64-setup\.exe/);
  });

  test("a failed architecture is skipped alone; the other one of the platform still ships", () => {
    const r = platformStep([...linuxX64, ...windowsX64, ...windowsArm]);
    expect(r.assets.some((f) => f.includes("arm64") && f.includes("linux"))).toBe(false);
    expect(r.assets).toContain("target/release-assets/Parla-1.2.3-linux-x86_64.deb");
    expect(r.summary).toContain("- linux-x86_64: published");
    expect(r.output).toContain("\nskipped= linux-arm64\n");
    expect(r.summary).toMatch(/- linux-arm64: skipped \(missing: .*linux-arm64\.deb .*aarch64-unknown-linux-gnu\.cdx\.json\)/);
    expect(r.summary).toContain("- windows-arm64: published");
  });

  test("a package without its signature is still published, with a warning in the summary", () => {
    const r = platformStep([...linuxX64, ...sigsOf(linuxX64).slice(0, 1), ...windowsX64, ...sigsOf(windowsX64)]);
    expect(r.assets).toContain("target/release-assets/Parla-1.2.3-linux-x86_64.deb.minisig");
    expect(r.assets).toContain("target/release-assets/Parla-1.2.3-linux-x86_64.AppImage");
    expect(r.assets).toContain("target/release-assets/Parla-1.2.3-windows-x86_64-setup.exe.minisig");
    expect(r.summary).toContain("- linux-x86_64: published, no .minisig for: target/release-assets/Parla-1.2.3-linux-x86_64.AppImage\n");
    expect(r.summary).toContain("- windows-x86_64: published\n");
    // Signatures are not attestation subjects.
    expect(r.output).not.toContain(".minisig");
  });

  test("a platform missing one of its files is skipped whole", () => {
    const r = platformStep([linuxX64[0], ...windowsX64]);
    expect(r.assets.some((f) => f.includes("linux"))).toBe(false);
    expect(r.summary).toMatch(/- linux-x86_64: skipped \(missing: .*AppImage .*cdx\.json\)/);
  });

  test("with neither platform built, only macOS is published", () => {
    const r = platformStep([]);
    expect(r.assets).toEqual([]);
    expect(r.output).toBe("subjects<<EOF\n" + macSubjects + "EOF\nskipped= linux-x86_64 linux-arm64 windows-x86_64 windows-arm64\n");
    for (const p of ["linux-x86_64", "linux-arm64", "windows-x86_64", "windows-arm64"]) {
      expect(r.summary).toContain(`- ${p}: skipped`);
    }
  });

  test("pull requests that touch the Linux or Windows packaging run it", () => {
    const paths = wf.slice(wf.indexOf("pull_request:"), wf.indexOf("permissions:"));
    expect(paths).toContain("apps/desktop/linux/**");
    expect(paths).toContain("apps/desktop/windows/**");
  });

  test("the release notes say the Linux and Windows packages carry no code signature, only the update one", () => {
    const notes = wf.match(/^# [\s\S]*?\n(?=name:)/)![0];
    expect(notes).toMatch(/Linux and Windows packages are not code-signed/);
    expect(notes).toMatch(/\.minisig/);
    for (const page of ["install.mdx", "install.es.mdx", "install.ca.mdx"]) {
      const text = read(`site/content/docs/(desktop)/${page}`);
      expect(text, page).toContain("Parla-");
      // Every asset name the release uploads, both architectures.
      for (const arch of ["x86_64", "arm64"]) {
        expect(text, page).toContain(`-linux-${arch}.deb`);
        expect(text, page).toContain(`-linux-${arch}.AppImage`);
        expect(text, page).toContain(`-windows-${arch}-setup.exe`);
      }
      expect(text, page).not.toMatch(/linux-amd64|windows-x64/);
      expect(text, page).toMatch(/SmartScreen/);
      // How to check a download's update signature, with the published key.
      expect(text, page).toContain("minisign -V -P RWSzNEMEjHkKwHSSKFDbNnymnw3Jupp1Ih/aXOQXkoGSyOTqLHRk+geH");
      expect(text, page).toContain(".minisig");
    }
  });
});
