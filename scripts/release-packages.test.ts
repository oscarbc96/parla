// Covers the Linux and Windows release packages: the release:linux and
// release:windows tasks (run for real against shims of cargo, git and mise
// that log their argv and write the files the task expects next, so no Rust
// build happens), the packager config they rely on, and the release workflow
// jobs that run them.
import { describe, expect, setDefaultTimeout, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs";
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
    const out = run(["sh", join(root, "scripts/release/linux.sh")], {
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
    const out = run(["sh", join(root, "scripts/release/linux.sh")], t.env);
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
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-linux-amd64.deb"))).toBe(true);
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-linux-x86_64.AppImage"))).toBe(true);
    expect(calls.some((l) => l.startsWith("mise "))).toBe(false);
  });

  test("PARLA_LINUX_TARGET=aarch64 names the arm64 packages", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "scripts/release/linux.sh")], {
      ...t.env,
      PARLA_LINUX_TARGET: "aarch64-unknown-linux-gnu",
    });
    expect(out.code, out.stderr).toBe(0);
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-linux-arm64.deb"))).toBe(true);
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-linux-aarch64.AppImage"))).toBe(true);
  });

  test("rejects a target it has no package names for, before building", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "scripts/release/linux.sh")], { ...t.env, PARLA_LINUX_TARGET: "riscv64gc-unknown-linux-gnu" });
    expect(out.code).toBe(1);
    expect(t.calls().some((l) => l.startsWith("cargo "))).toBe(false);
  });

  test("packs no plugins: the app installs them from the signed plugin index", () => {
    for (const script of ["linux.sh", "windows.sh"]) {
      const t = repoWithShims();
      const out = run(["sh", join(root, "scripts/release", script)], t.env);
      expect(out.code, out.stderr).toBe(0);
      expect(t.calls(), script).not.toContain("mise run client-plugins:package");
    }
  });

  test("renders the app icons when one is missing", () => {
    const t = repoWithShims({ icons: false });
    const out = run(["sh", join(root, "scripts/release/linux.sh")], t.env);
    expect(out.code, out.stderr).toBe(0);
    expect(t.calls()).toContain("cargo run -q -p parla --example app_icons");
  });
});

describe("release:windows", () => {
  test("builds the x64 binary, packages the NSIS installer and names it by version and arch", () => {
    const t = repoWithShims();
    const out = run(["sh", join(root, "scripts/release/windows.sh")], t.env);
    expect(out.code, out.stderr).toBe(0);
    const calls = t.calls();
    expect(calls.filter((l) => l.startsWith("cargo build "))).toEqual([
      "cargo build --release -p parla --target x86_64-pc-windows-msvc",
    ]);
    expect(calls.find((l) => l.startsWith("cargo packager "))).toBe(
      `cargo packager -p parla --release --formats nsis --target x86_64-pc-windows-msvc --out-dir ${t.repo}/target/release-assets`,
    );
    expect(existsSync(join(t.repo, "target/release-assets/Parla-1.2.3-windows-x64-setup.exe"))).toBe(true);
    expect(calls.some((l) => l.startsWith("cargo run "))).toBe(false);
  });

  test("renders the icons when icon.ico is missing (the installer and exe icon)", () => {
    const t = repoWithShims({ icons: false });
    const out = run(["sh", join(root, "scripts/release/windows.sh")], t.env);
    expect(out.code, out.stderr).toBe(0);
    const calls = t.calls();
    const render = calls.indexOf("cargo run -q -p parla --example app_icons");
    expect(render).toBeGreaterThanOrEqual(0);
    expect(render).toBeLessThan(calls.findIndex((l) => l.startsWith("cargo build ")));
  });
});

describe("packager formats", () => {
  test("every format in the packager config is built by exactly one release task", () => {
    const cargo = read("crates/parla/Cargo.toml");
    const formats = JSON.parse(cargo.match(/^formats = (\[.*\])$/m)![1]) as string[];
    const passed = ["mise-tasks/release/app", "scripts/release/linux.sh", "scripts/release/windows.sh"].flatMap((task) =>
      [...read(task).matchAll(/cargo packager .*--formats ([a-z,]+)/g)].flatMap((m) =>
        m[1].split(","),
      ),
    );
    expect(passed.sort()).toEqual([...formats].sort());
  });
});

describe("platform release tasks", () => {
  test("release:linux and release:windows run their scripts through sh (no executable bit needed)", () => {
    const mise = read("mise.toml");
    expect(mise).toContain('[tasks."release:linux"]');
    expect(mise).toContain('run = "sh scripts/release/linux.sh"');
    expect(mise).toContain('[tasks."release:windows"]');
    expect(mise).toContain('run = "sh scripts/release/windows.sh"');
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
  const TAG = "startsWith(github.ref, 'refs/tags/client-v')";
  const NOT_TAG = "${{ !startsWith(github.ref, 'refs/tags/client-v') }}";
  /** The text of one job, from its key to the next top-level job key. */
  const job = (name: string) => {
    const m = wf.match(new RegExp(`\\n  ${name}:\\n([\\s\\S]*?)(?=\\n  [a-z-]+:\\n|$)`));
    expect(m, `job ${name}`).not.toBeNull();
    return m![1];
  };

  test("the linux-build job builds on Ubuntu with release:linux and uploads the packages and their SBOM", () => {
    const j = job("linux-build");
    expect(j).toContain("runs-on: ubuntu-");
    expect(j).toContain("mise run release:linux");
    expect(j).toContain("PARLA_SBOM_TARGET: x86_64-unknown-linux-gnu");
    expect(j).toContain("mise run release:sbom");
    expect(j).toContain("name: release-linux");
    expect(j).toContain("Parla-*-linux-amd64.deb");
    expect(j).toContain("Parla-*-linux-x86_64.AppImage");
    expect(j).toContain("Parla-*-x86_64-unknown-linux-gnu.cdx.json");
    // Nothing to wait for: plugins are not built into the app.
    expect(j).not.toContain("needs:");
    expect(j).not.toContain("release-client-plugins");
    expect(j).toContain("PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: ${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
  });

  test("the windows-build job builds on Windows with release:windows and uploads the installer and its SBOM", () => {
    const j = job("windows-build");
    expect(j).toContain("runs-on: windows-");
    expect(j).toContain("mise run release:windows");
    expect(j).toContain("PARLA_SBOM_TARGET: x86_64-pc-windows-msvc");
    expect(j).toContain("mise run release:sbom");
    expect(j).toContain("name: release-windows");
    expect(j).toContain("Parla-*-windows-x64-setup.exe");
    expect(j).toContain("Parla-*-x86_64-pc-windows-msvc.cdx.json");
    expect(j).not.toContain("needs:");
    expect(j).toContain("PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: ${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
  });

  test("a client tag build fails early when the plugin index public key is empty", () => {
    // Without the key the app could never verify the plugin index, so a
    // release would ship with no way to install official plugins.
    const jobs = (Bun.YAML.parse(wf) as any).jobs;
    for (const name of ["macos-binary", "linux-build", "windows-build"]) {
      const steps = jobs[name].steps as any[];
      const guard = steps.findIndex((s) => s.name === "Require the plugin index key");
      expect(guard, name).toBeGreaterThan(-1);
      const step = steps[guard];
      expect(step.if, name).toBe("startsWith(github.ref, 'refs/tags/client-v')");
      expect(step.shell, name).toBe("bash");
      expect(step.env.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY, name).toBe("${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
      expect(step.run, name).toContain('[ -z "${PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY:-}" ]');
      const build = steps.findIndex((s) => /release:(app|linux|windows)/.test(s.run ?? ""));
      expect(guard, name).toBeLessThan(build);
      const empty = Bun.spawnSync(["bash", "-c", step.run], { env: { PATH: process.env.PATH ?? "" } });
      expect(empty.exitCode, name).not.toBe(0);
      const set = Bun.spawnSync(["bash", "-c", step.run], {
        env: { PATH: process.env.PATH ?? "", PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY: "RWQkey" },
      });
      expect(set.exitCode, name).toBe(0);
    }
  });

  describe("parallel macOS build", () => {
    const jobs = (Bun.YAML.parse(wf) as any).jobs;
    const uses = (j: any, action: string) => j.steps.filter((s: any) => (s.uses ?? "").startsWith(action));
    const download = (j: any, name: string) =>
      uses(j, "actions/download-artifact").find((s: any) => s.with.name === name);

    test("no plugin packages are built or downloaded; the release is checked before compiling", () => {
      expect(jobs.plugins).toBeUndefined();
      for (const name of ["macos-binary", "linux-build", "windows-build", "publish"]) {
        expect(download(jobs[name], "release-client-plugins"), name).toBeUndefined();
        expect(JSON.stringify(jobs[name]), name).not.toContain("PARLA_PREBUILT_CLIENT_PLUGINS");
      }
      for (const name of ["macos-binary", "linux-build", "windows-build"]) {
        expect(jobs[name].needs, name).toBeUndefined();
      }
      const steps = jobs["macos-binary"].steps;
      const at = (re: RegExp) => steps.findIndex((s: any) => re.test(s.run ?? ""));
      expect(at(/release:version-check/)).toBeGreaterThanOrEqual(0);
      expect(at(/i18n:check/)).toBeGreaterThanOrEqual(0);
      expect(at(/release:version-check/)).toBeLessThan(at(/release:app/));
      expect(at(/i18n:check/)).toBeLessThan(at(/release:app/));
    });

    test("each architecture compiles on its own runner with its own Cargo cache", () => {
      const b = jobs["macos-binary"];
      expect(b.strategy.matrix.target).toEqual(["aarch64-apple-darwin", "x86_64-apple-darwin"]);
      const setup = b.steps.find((s: any) => s.uses === "./.github/actions/setup");
      expect(setup.with["rust-cache-key"]).toContain("${{ matrix.target }}");
      const build = b.steps.find((s: any) => /release:app/.test(s.run ?? ""));
      expect(build.run).toBe("mise run release:app -- --binary");
      expect(build.env.PARLA_RELEASE_TARGETS).toBe("${{ matrix.target }}");
      expect(build.env.PARLA_UPDATE_PUBLIC_KEY).toBe("${{ vars.PARLA_UPDATE_PUBLIC_KEY }}");
      expect(build.env.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY).toBe("${{ vars.PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY }}");
      const up = uses(b, "actions/upload-artifact");
      expect(up.map((s: any) => s.with.name)).toEqual(["release-binary-${{ matrix.target }}"]);
      expect(up[0].with.path).toBe("target/${{ matrix.target }}/release/parla");
    });

    test("macos-build packages the arm64, x86_64 and universal apps, one artifact each, for the signing jobs", () => {
      const j = jobs["macos-build"];
      expect(j.needs).toBe("macos-binary");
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
      expect(jobs["macos-package"].needs).toBe("macos-build");
      expect(jobs["macos-sign"]).toBeUndefined();
      expect(jobs["macos-unsigned"]).toBeUndefined();
    });

    test("macos-package runs one job per variant, each with its own app, dmg and artifact", () => {
      const j = jobs["macos-package"];
      expect(j.name).toBe("macos-package-${{ matrix.variant }}");
      expect(j.strategy.matrix.variant).toEqual(["arm64", "x86_64", "universal"]);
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

    test("macos-package signs, notarizes and update-signs only on client-v tags, in the release-client environment", () => {
      const j = jobs["macos-package"];
      expect(j.if).toBeUndefined();
      expect(j.environment).toBe("${{ startsWith(github.ref, 'refs/tags/client-v') && 'release-client' || '' }}");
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

  test("a Linux or Windows failure never blocks the macOS release", () => {
    expect(job("linux-build")).toContain("continue-on-error: true");
    expect(job("windows-build")).toContain("continue-on-error: true");
    const p = job("publish");
    expect(p).toMatch(/needs: \[macos-package, linux-build, windows-build\]/);
    // Runs once the others finish, whatever their result, if macOS signed.
    expect(p).toContain(
      "if: ${{ always() && startsWith(github.ref, 'refs/tags/client-v') && needs.macos-package.result == 'success' }}",
    );
    for (const step of ["Download Linux packages", "Download Windows installer"]) {
      const at = p.indexOf(`- name: ${step}`);
      expect(p.slice(at, p.indexOf("uses:", at)), step).toContain("continue-on-error: true");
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
      expect(script, step).not.toContain("linux-amd64.deb");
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

  const linuxFiles = [
    "Parla-1.2.3-linux-amd64.deb",
    "Parla-1.2.3-linux-x86_64.AppImage",
    "Parla-1.2.3-x86_64-unknown-linux-gnu.cdx.json",
  ];
  const windowsFiles = ["Parla-1.2.3-windows-x64-setup.exe", "Parla-1.2.3-x86_64-pc-windows-msvc.cdx.json"];

  test("with every package built, publish lists, attests and reports them all", () => {
    const r = platformStep([...linuxFiles, ...windowsFiles]);
    expect(r.assets).toEqual([...linuxFiles, ...windowsFiles].map((f) => `target/release-assets/${f}`));
    expect(r.output).toBe(
      "subjects<<EOF\n" +
        "target/release-assets/Parla-1.2.3-macos-arm64.dmg\n" +
        "target/release-assets/Parla-1.2.3-macos-x86_64.dmg\n" +
        "target/release-assets/Parla-1.2.3-macos-universal.dmg\n" +
        "target/release-assets/Parla-1.2.3-linux-amd64.deb\n" +
        "target/release-assets/Parla-1.2.3-linux-x86_64.AppImage\n" +
        "target/release-assets/Parla-1.2.3-windows-x64-setup.exe\n" +
        "EOF\n",
    );
    expect(r.summary).toBe("- linux: published\n- windows: published\n");
  });

  test("a failed platform is skipped and named in the summary; macOS is still attested", () => {
    const r = platformStep(linuxFiles);
    expect(r.assets).toEqual(linuxFiles.map((f) => `target/release-assets/${f}`));
    for (const v of ["arm64", "x86_64", "universal"]) expect(r.output).toContain(`Parla-1.2.3-macos-${v}.dmg`);
    expect(r.output).not.toContain("windows");
    expect(r.summary).toContain("- linux: published");
    expect(r.summary).toMatch(/- windows: skipped \(missing: .*windows-x64-setup\.exe/);
  });

  test("a platform missing one of its files is skipped whole", () => {
    const r = platformStep([linuxFiles[0], ...windowsFiles]);
    expect(r.assets.some((f) => f.includes("linux"))).toBe(false);
    expect(r.summary).toMatch(/- linux: skipped \(missing: .*AppImage .*cdx\.json\)/);
  });

  test("with neither platform built, only macOS is published", () => {
    const r = platformStep([]);
    expect(r.assets).toEqual([]);
    expect(r.output).toBe(
      "subjects<<EOF\n" +
        "target/release-assets/Parla-1.2.3-macos-arm64.dmg\n" +
        "target/release-assets/Parla-1.2.3-macos-x86_64.dmg\n" +
        "target/release-assets/Parla-1.2.3-macos-universal.dmg\n" +
        "EOF\n",
    );
    expect(r.summary).toContain("- linux: skipped");
    expect(r.summary).toContain("- windows: skipped");
  });

  test("pull requests that touch the Linux or Windows packaging run it", () => {
    const paths = wf.slice(wf.indexOf("pull_request:"), wf.indexOf("permissions:"));
    expect(paths).toContain("crates/parla/linux/**");
    expect(paths).toContain("crates/parla/windows/**");
  });

  test("the release notes say the Linux and Windows packages are not signed", () => {
    const notes = wf.match(/^# [\s\S]*?\n(?=name:)/)![0];
    expect(notes).toMatch(/Linux and Windows packages are not signed/);
    for (const page of ["install.mdx", "install.es.mdx", "install.ca.mdx"]) {
      const text = read(`site/content/docs/${page}`);
      expect(text, page).toContain("Parla-");
      expect(text, page).toMatch(/\.deb/);
      expect(text, page).toMatch(/AppImage/);
      expect(text, page).toMatch(/setup\.exe/);
      expect(text, page).toMatch(/SmartScreen/);
    }
  });
});
