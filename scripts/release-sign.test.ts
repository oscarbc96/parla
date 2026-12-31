// Covers the release signing tasks: signing-mode, keychain, sign, dmg, verify,
// sums, update-sign, package-sign and cleanup. The tasks run for real; the tools they call
// (codesign, security, hdiutil, ...) are shims first on PATH that log their
// argv and print the minimal output each task parses.
import { describe, expect, setDefaultTimeout, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// These spawn many shell processes; a busy machine can exceed the 5 s default.
setDefaultTimeout(60_000);

const root = join(import.meta.dir, "..");
const entitlements = join(root, "apps/desktop/macos/Parla.entitlements");

function run(
  args: string[],
  opts: { cwd?: string; env?: Record<string, string | undefined> } = {},
) {
  const p = Bun.spawnSync(args, {
    cwd: opts.cwd ?? root,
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

/** Puts the call's Dock icon helper in `app`, as release:app does. */
function addCallHelper(app: string) {
  const macos = join(app, "Contents/Helpers/Parla Call.app/Contents/MacOS");
  mkdirSync(macos, { recursive: true });
  writeExec(join(macos, "parla_call"), "fake mach-o\n");
}

/** A tiny app bundle; the `file` shim decides which entries are Mach-O. */
function makeApp(dir: string, withHelper = false) {
  const app = join(dir, "Parla.app");
  const macos = join(app, "Contents", "MacOS");
  mkdirSync(macos, { recursive: true });
  writeExec(join(macos, "Parla"), "fake mach-o\n");
  if (withHelper) {
    const fw = join(app, "Contents", "Frameworks", "Helper.app", "Contents", "MacOS");
    mkdirSync(fw, { recursive: true });
    writeExec(join(fw, "Helper"), "fake mach-o\n");
  }
  // A non-Mach-O resource that must not be signed as a binary.
  mkdirSync(join(app, "Contents", "Resources"), { recursive: true });
  writeFileSync(join(app, "Contents", "Resources", "Info.txt"), "hi");
  return app;
}

const fileShim = `if [ "$1" = "-b" ]; then
  case "$2" in
    */Contents/MacOS/*) printf 'Mach-O 64-bit executable\\n' ;;
    *) printf 'ASCII text\\n' ;;
  esac
fi
exit 0
`;

function codesignShim(opts: {
  entitlements: string;
  requirement?: string;
  flags?: string;
  /** The call's Dock icon helper; by default it has the runtime flag and no entitlements. */
  helperEntitlements?: string;
  helperFlags?: string;
}): string {
  const runtime = "CodeDirectory v=20400 size=1 flags=0x10000(runtime) hashes=1+0 location=embedded";
  return `if [ "$1" = "-d" ] && [ "$2" = "--entitlements" ]; then
  case "$4" in
    *"/Parla Call.app")
      ${opts.helperEntitlements ? `cat ${sh(opts.helperEntitlements)}` : ":"}
      exit 0 ;;
  esac
  if [ "$3" = ":-" ]; then cat ${sh(opts.entitlements)}; else cat ${sh(opts.entitlements)} > "$3"; fi
  exit 0
fi
if [ "$1" = "-dv" ]; then
  case "$2" in
    *"/Parla Call.app") printf '%s\\n' ${sh(opts.helperFlags ?? runtime)}; exit 0 ;;
  esac
  printf '%s\\n' ${sh(opts.flags ?? runtime)}
  exit 0
fi
if [ "$1" = "-d" ] && [ "$2" = "-r-" ]; then
  printf '%s\\n' ${sh(opts.requirement ?? 'designated => identifier "com.justparla.parla"')}
  exit 0
fi
exit 0
`;
}

function securityShim(opts: { keychains?: string[] } = {}): string {
  const keychains = opts.keychains ?? ["/Library/Keychains/System.keychain"];
  return `if [ "$1" = "list-keychains" ] && [ "$4" != "-s" ]; then
${keychains.map((k) => `  printf '    "%s"\\n' ${sh(k)}`).join("\n")}
  exit 0
fi
if [ "$1" = "import" ]; then
  if [ -f "$2" ]; then printf 'import-p12: present\\n'; else printf 'import-p12: missing\\n'; fi >> "$LOG"
fi
if [ "$1" = "set-key-partition-list" ]; then
  if [ -f "$RUNNER_TEMP/cert.p12" ]; then printf 'partition-list-p12: present\\n'; else printf 'partition-list-p12: missing\\n'; fi >> "$LOG"
fi
exit 0
`;
}

/**
 * Records the staging tree the dmg task hands to hdiutil, then writes the
 * image; attach reports a mount under /Volumes, convert writes its output.
 */
const hdiutilShim = `if [ "$1" = "attach" ]; then
  printf '/dev/disk9\\tGUID_partition_scheme\\t\\n/dev/disk9s1\\tApple_HFS\\t/Volumes/Parla\\n'
  exit 0
fi
if [ "$1" = "convert" ]; then
  prev=
  for a in "$@"; do
    [ "$prev" = "-o" ] && : > "$a"
    prev=$a
  done
  exit 0
fi
if [ "$1" = "create" ]; then
  stage=
  out=
  prev=
  for a in "$@"; do
    [ "$prev" = "-srcfolder" ] && stage=$a
    prev=$a
    out=$a
  done
  if [ -d "$stage" ]; then
    printf 'stage:' >> "$LOG"
    for entry in "$stage"/* "$stage"/.[!.]*; do
      # The /Applications link dangles off macOS (CI runs these tests on Linux).
      [ -e "$entry" ] || [ -L "$entry" ] || continue
      printf ' %s' "\${entry##*/}" >> "$LOG"
    done
    printf '\\n' >> "$LOG"
    printf 'applications-link: %s\\n' "$(readlink "$stage/Applications" 2>/dev/null || true)" >> "$LOG"
  fi
  : > "$out"
fi
exit 0
`;

/** Draws the dmg background (JXA) into its out dir; Finder layout logs only. */
const osascriptShim = `if [ "$1" = "-l" ]; then
  printf 'background: %s|%s|%s\\n' "$4" "$5" "$6" >> "$LOG"
  : > "$4/background.png"
  : > "$4/background@2x.png"
fi
exit 0
`;

/** Joins the 1x and 2x backgrounds into the -out TIFF. */
const tiffutilShim = `prev=
for a in "$@"; do
  [ "$prev" = "-out" ] && : > "$a"
  prev=$a
done
exit 0
`;

/** The dmg tools: hdiutil, Finder's osascript, tiffutil and a universal lipo. */
function dmgTools(extra: Record<string, string> = {}): Record<string, string> {
  return {
    hdiutil: hdiutilShim,
    osascript: osascriptShim,
    tiffutil: tiffutilShim,
    lipo: `printf 'x86_64 arm64\\n'\nexit 0\n`,
    ...extra,
  };
}

function otoolShim(deps: string[]): string {
  return `if [ "$1" = "-L" ]; then
  printf '%s:\\n' "$2"
${deps.map((d) => `  printf '  %s (compatibility version 1.0.0, current version 1.0.0)\\n' ${sh(d)}`).join("\n")}
fi
exit 0
`;
}

const noopShim = "exit 0\n";

const selfSignedSecrets = {
  MACOS_SELF_SIGNED_P12: "ZmFrZS1zZWxmLXNpZ25lZC1wMTI=",
  MACOS_SELF_SIGNED_PASSWORD: "self-sekret-pass-456",
};

const noSigningSecrets: Record<string, string | undefined> = {
  MACOS_SELF_SIGNED_P12: undefined,
  MACOS_SELF_SIGNED_PASSWORD: undefined,
  MACOS_DEVELOPER_ID_P12: undefined,
  MACOS_DEVELOPER_ID_PASSWORD: undefined,
  NOTARY_KEY_P8: undefined,
  NOTARY_KEY_ID: undefined,
  NOTARY_ISSUER: undefined,
};

// Fake App Store Connect API key: the contents, key id and issuer are all
// treated as secrets and must never reach stdout or stderr.
const notarySecrets = {
  NOTARY_KEY_P8: "-----BEGIN PRIVATE KEY-----\nZmFrZS1ub3Rhcnkta2V5LWJvZHk=\n-----END PRIVATE KEY-----\n",
  NOTARY_KEY_ID: "FAKEKEY123",
  NOTARY_ISSUER: "69a6de70-0000-47e3-e053-5b8c7c11a4d1",
};
const notaryKeyBody = "ZmFrZS1ub3Rhcnkta2V5LWJvZHk="; // gitleaks:allow (fake test value)

const teamId = "ABCDE12345";
const developerIdName = `Developer ID Application: Example Maintainer (${teamId})`;

// A fake "Developer ID Application" certificate (self-issued, never trusted),
// generated once per run, so the keychain task's real openssl parsing runs.
let devIdCert: { p12: string; password: string } | undefined;

function developerIdCert() {
  if (!devIdCert) {
    const dir = makeTemp("parla-devid-cert-");
    const password = "devid-sekret-pass-789"; // gitleaks:allow (throwaway test certificate)
    const req = run(
      [
        "openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
        "-subj", `/CN=${developerIdName}/OU=${teamId}/O=Example Maintainer/C=US`,
        "-keyout", join(dir, "key.pem"), "-out", join(dir, "cert.pem"),
      ],
      { cwd: dir },
    );
    expect(req.code, req.stderr).toBe(0);
    const p12 = run(
      [
        "openssl", "pkcs12", "-export", "-inkey", join(dir, "key.pem"), "-in", join(dir, "cert.pem"),
        "-out", join(dir, "cert.p12"), "-passout", `pass:${password}`,
      ],
      { cwd: dir },
    );
    expect(p12.code, p12.stderr).toBe(0);
    devIdCert = { p12: readFileSync(join(dir, "cert.p12")).toString("base64"), password };
  }
  return devIdCert;
}

function developerIdSecrets() {
  const cert = developerIdCert();
  return {
    MACOS_DEVELOPER_ID_P12: cert.p12,
    MACOS_DEVELOPER_ID_PASSWORD: cert.password,
    ...notarySecrets,
  };
}

// A real self-signed certificate for the tests that exercise the keychain's
// import path; generated once per run through the owner's own task.
let realCert: { p12: string; password: string } | undefined;

function selfSignedCert() {
  if (!realCert) {
    const dir = makeTemp("parla-cert-");
    const out = run(["mise-tasks/release/self-signed-cert", "--", dir]);
    expect(out.code, out.stderr).toBe(0);
    realCert = {
      p12: readFileSync(join(dir, "parla-release.p12.b64"), "utf8"),
      password: readFileSync(join(dir, "password.txt"), "utf8"),
    };
  }
  return realCert;
}

describe("release signing mode", () => {
  test("selects self-signed and writes the job summary", () => {
    const dir = makeTemp("parla-signing-mode-");
    const summary = join(dir, "summary.md");
    writeFileSync(summary, "");
    const out = run(["mise-tasks/release/signing-mode"], {
      env: { ...noSigningSecrets, ...selfSignedSecrets, GITHUB_STEP_SUMMARY: summary },
    });
    expect(out.code).toBe(0);
    expect(out.stdout).toBe("self-signed\n");
    expect(readFileSync(summary, "utf8")).toBe("Signing mode: self-signed\n");
  });

  test("selects adhoc and warns about repeated keychain prompts", () => {
    const out = run(["mise-tasks/release/signing-mode"], {
      env: { ...noSigningSecrets, GITHUB_STEP_SUMMARY: undefined },
    });
    expect(out.code).toBe(0);
    expect(out.stdout).toBe("adhoc\n");
    expect(out.stderr).toMatch(/keychain/i);
    expect(out.stderr).toMatch(/every update/i);
  });

  test("fails on an incomplete self-signed configuration naming the missing variable", () => {
    const p12Only = run(["mise-tasks/release/signing-mode"], {
      env: {
        ...noSigningSecrets,
        MACOS_SELF_SIGNED_P12: selfSignedSecrets.MACOS_SELF_SIGNED_P12,
      },
    });
    expect(p12Only.code).not.toBe(0);
    expect(p12Only.stderr).toContain("MACOS_SELF_SIGNED_PASSWORD");
    expect(p12Only.stdout).not.toContain("self-signed");
    expect(p12Only.stdout + p12Only.stderr).not.toContain(
      selfSignedSecrets.MACOS_SELF_SIGNED_P12,
    );

    const passwordOnly = run(["mise-tasks/release/signing-mode"], {
      env: {
        ...noSigningSecrets,
        MACOS_SELF_SIGNED_PASSWORD: selfSignedSecrets.MACOS_SELF_SIGNED_PASSWORD,
      },
    });
    expect(passwordOnly.code).not.toBe(0);
    expect(passwordOnly.stderr).toContain("MACOS_SELF_SIGNED_P12");
    expect(passwordOnly.stdout + passwordOnly.stderr).not.toContain(
      selfSignedSecrets.MACOS_SELF_SIGNED_PASSWORD,
    );
  });

  test("never prints secret values", () => {
    const out = run(["mise-tasks/release/signing-mode"], {
      env: { ...noSigningSecrets, ...selfSignedSecrets },
    });
    expect(out.code).toBe(0);
    const combined = out.stdout + out.stderr;
    for (const value of Object.values(selfSignedSecrets)) {
      expect(combined).not.toContain(value);
    }
  });
});

describe("release sign task", () => {
  test("sign_self_signed_uses_the_hash_a_timestamp_and_entitlements", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const identity = join(dir, "identity");
    const sha1 = "0123456789ABCDEF0123456789ABCDEF01234567";
    writeFileSync(identity, `${sha1}\n`);
    const tools = fakeTools(dir, { codesign: codesignShim({ entitlements }), file: fileShim });
    const out = run(["mise-tasks/release/sign", "--", app, "--identity-file", identity], {
      env: { ...noSigningSecrets, ...tools.env },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls().filter((l) => l.startsWith("codesign "));
    // The main executable and the bundle, not the resource file.
    expect(calls).toHaveLength(2);
    for (const call of calls) {
      expect(call).toContain("--options runtime");
      expect(call).toContain(`--entitlements ${entitlements}`);
      expect(call).toContain(`--sign ${sha1}`);
      expect(call).toContain("--timestamp");
    }
    expect(calls.at(-1)).toMatch(new RegExp(` ${app.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`));
    // The task itself never prints the identity hash.
    expect(out.stdout + out.stderr).not.toContain(sha1);
  });

  test("sign_adhoc_does_not_timestamp", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const tools = fakeTools(dir, { codesign: codesignShim({ entitlements }), file: fileShim });
    const out = run(["mise-tasks/release/sign", "--", app, "--adhoc"], {
      env: { ...noSigningSecrets, ...tools.env },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls().filter((l) => l.startsWith("codesign "));
    expect(calls).toHaveLength(2);
    for (const call of calls) {
      expect(call).toContain("--sign - ");
      expect(call).toContain(`--entitlements ${entitlements}`);
      expect(call).not.toContain("timestamp");
    }
  });

  test("sign_never_uses_deep", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir, true);
    const identity = join(dir, "identity");
    writeFileSync(identity, "0123456789ABCDEF0123456789ABCDEF01234567\n");
    const tools = fakeTools(dir, { codesign: codesignShim({ entitlements }), file: fileShim });
    const out = run(["mise-tasks/release/sign", "--", app, "--identity-file", identity], {
      env: { ...noSigningSecrets, ...tools.env },
    });
    expect(out.code, out.stderr).toBe(0);
    expect(tools.calls().join("\n")).not.toContain("--deep");
    expect(out.stdout + out.stderr).not.toContain("--deep");
  });

  test("sign signs nested Mach-O before the app", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir, true);
    const identity = join(dir, "identity");
    writeFileSync(identity, "0123456789ABCDEF0123456789ABCDEF01234567\n");
    const tools = fakeTools(dir, { codesign: codesignShim({ entitlements }), file: fileShim });
    const out = run(["mise-tasks/release/sign", "--", app, "--identity-file", identity], {
      env: { ...noSigningSecrets, ...tools.env },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls().filter((l) => l.startsWith("codesign "));
    expect(calls).toHaveLength(3);
    const helperIdx = calls.findIndex((l) => l.includes("Helper.app/Contents/MacOS/Helper"));
    const mainIdx = calls.findIndex((l) => l.includes("/Contents/MacOS/Parla"));
    const appIdx = calls.findIndex((l) => l.endsWith(` ${app}`));
    expect(helperIdx).toBeGreaterThanOrEqual(0);
    expect(mainIdx).toBeGreaterThanOrEqual(0);
    expect(appIdx).toBeGreaterThanOrEqual(0);
    expect(helperIdx).toBeLessThan(mainIdx);
    expect(mainIdx).toBeLessThan(appIdx);
  });

  test("sign signs the call's Dock icon helper as its own bundle, without the microphone and camera", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const helper = join(app, "Contents/Helpers/Parla Call.app");
    mkdirSync(join(helper, "Contents/MacOS"), { recursive: true });
    writeExec(join(helper, "Contents/MacOS/parla_call"), "fake mach-o\n");
    const identity = join(dir, "identity");
    writeFileSync(identity, "0123456789ABCDEF0123456789ABCDEF01234567\n");
    for (const mode of [["--adhoc"], ["--identity-file", identity]]) {
      const tools = fakeTools(makeTemp("parla-sign-"), { codesign: codesignShim({ entitlements }), file: fileShim });
      const out = run(["mise-tasks/release/sign", "--", app, ...mode], { env: { ...noSigningSecrets, ...tools.env } });
      expect(out.code, out.stderr).toBe(0);
      const calls = tools.calls().filter((l) => l.startsWith("codesign "));
      expect(calls).toHaveLength(3);
      expect(calls[0]).toEndWith(` ${helper}`);
      expect(calls[0]).toContain("--options runtime");
      expect(calls[0]).not.toContain("--entitlements");
      expect(calls[2]).toEndWith(` ${app}`);
      expect(calls[2]).toContain(`--entitlements ${entitlements}`);
    }
  });

  test("sign rejects an empty identity file", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const identity = join(dir, "identity");
    writeFileSync(identity, "\n");
    const out = run(["mise-tasks/release/sign", "--", app, "--identity-file", identity], {
      env: noSigningSecrets,
    });
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("signing identity file is empty");
  });
});

describe("release dmg task", () => {
  function dmgEnv(dir: string, tools: Shims) {
    return { ...noSigningSecrets, ...tools.env, PARLA_RELEASE_ASSETS: join(dir, "assets") };
  }

  test("dmg_self_signed_uses_a_timestamp_and_masks_the_hash", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const identity = join(dir, "identity");
    const sha1 = "0123456789ABCDEF0123456789ABCDEF01234567";
    writeFileSync(identity, `${sha1}\n`);
    const tools = fakeTools(dir, dmgTools({ codesign: codesignShim({ entitlements }) }));
    const out = run(["mise-tasks/release/dmg", "--", app, "0.0.0", "--identity-file", identity], {
      env: dmgEnv(dir, tools),
    });
    expect(out.code, out.stderr).toBe(0);
    const dmg = join(dir, "assets", "Parla-0.0.0-macos-universal.dmg");
    const calls = tools.calls();
    const hdiutil = calls.find((l) => l.startsWith("hdiutil create "));
    expect(hdiutil).toContain("-volname Parla");
    expect(hdiutil).toContain(`-srcfolder `);
    expect(hdiutil).toContain("-fs HFS+");
    expect(hdiutil).toContain("-format UDRW");
    const convert = calls.find((l) => l.startsWith("hdiutil convert "));
    expect(convert).toContain("-format UDZO");
    expect(convert).toEndWith(` -o ${dmg}`);
    expect(calls).toContain("stage: Applications Parla.app .background");
    expect(calls).toContain("applications-link: /Applications");
    expect(existsSync(dmg)).toBe(true);
    const codesign = calls.filter((l) => l.startsWith("codesign "));
    expect(codesign).toHaveLength(1);
    expect(codesign[0]).toContain("--timestamp");
    expect(codesign[0]).toContain(`--sign ${sha1}`);
    expect(codesign[0]).toEndWith(` ${dmg}`);
    expect(out.stdout).toContain(`wrote ${dmg}`);
    expect(out.stdout + out.stderr).not.toContain(sha1);
  });

  test("dmg_adhoc_does_not_timestamp", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const tools = fakeTools(dir, dmgTools({ codesign: codesignShim({ entitlements }) }));
    const out = run(["mise-tasks/release/dmg", "--", app, "0.0.0", "--adhoc"], {
      env: dmgEnv(dir, tools),
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    const codesign = calls.filter((l) => l.startsWith("codesign "));
    expect(codesign).toHaveLength(1);
    expect(codesign[0]).toContain("--force --sign - ");
    expect(codesign[0]).not.toContain("timestamp");
    expect(calls).toContain("stage: Applications Parla.app .background");
    expect(calls).toContain("applications-link: /Applications");
  });

  test("dmg_window_has_the_background_and_the_finder_layout", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const tools = fakeTools(dir, dmgTools({ codesign: codesignShim({ entitlements }) }));
    const out = run(["mise-tasks/release/dmg", "--", app, "1.2.3", "--adhoc"], {
      env: dmgEnv(dir, tools),
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    // The background carries the version and the architecture, coloured from the tokens.
    const bg = calls.find((l) => l.startsWith("background: "));
    expect(bg).toMatch(/\/\.background\|1\.2\.3\|Universal \(Apple silicon and Intel\)$/);
    expect(calls.some((l) => l.includes("dmg-background.js") && l.endsWith("parla.tokens.json"))).toBe(true);
    const tiff = calls.find((l) => l.startsWith("tiffutil "));
    expect(tiff).toContain("-cathidpicheck");
    expect(tiff).toEndWith("/.background/background.tiff");
    // Finder lays the window out on the mounted read-write image, before it is compressed.
    const order = [
      calls.findIndex((l) => l.startsWith("hdiutil create ")),
      calls.findIndex((l) => l.startsWith("hdiutil attach ")),
      calls.findIndex((l) => l.startsWith("osascript ") && l.includes("dmg-layout.applescript")),
      calls.findIndex((l) => l.startsWith("hdiutil detach /Volumes/Parla")),
      calls.findIndex((l) => l.startsWith("hdiutil convert ")),
      calls.findIndex((l) => l.startsWith("codesign ")),
    ];
    for (const i of order) expect(i, calls.join("\n")).toBeGreaterThanOrEqual(0);
    expect([...order].sort((a, b) => a - b)).toEqual(order);
    expect(calls.find((l) => l.includes("dmg-layout.applescript"))).toEndWith(" Parla");
  });

  test("dmg_survives_a_busy_volume_that_is_already_gone", () => {
    // v0.0.4: "couldn't eject disk5 - Resource busy", then the forced detach
    // found nothing to detach. A volume that is no longer mounted counts as
    // detached, and the image is still converted and signed.
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const busy = hdiutilShim.replace(
      'if [ "$1" = "attach" ]; then',
      'if [ "$1" = "detach" ]; then\n  echo "hdiutil: couldn\'t eject \\"disk5\\" - Resource busy" >&2\n  exit 1\nfi\nif [ "$1" = "attach" ]; then',
    );
    const tools = fakeTools(dir, dmgTools({ hdiutil: busy, codesign: codesignShim({ entitlements }) }));
    const out = run(["mise-tasks/release/dmg", "--", app, "1.2.3", "--adhoc"], {
      env: dmgEnv(dir, tools),
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls.some((l) => l.startsWith("hdiutil detach /Volumes/Parla"))).toBe(true);
    expect(calls.some((l) => l.startsWith("hdiutil convert "))).toBe(true);
  });

  test("dmg_detaches_the_image_device_when_the_volume_unmounts_but_stays_attached", () => {
    // CI: the eject of disk5 is refused, the volume unmounts anyway, and the
    // image stays attached, so convert fails with "Resource temporarily
    // unavailable". The task detaches the image's device and converts again.
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const flaky = hdiutilShim.replace(
      'if [ "$1" = "convert" ]; then',
      'if [ "$1" = "convert" ] && [ ! -e "$LOG.converted" ]; then\n  : > "$LOG.converted"\n  echo "hdiutil: convert failed - Resource temporarily unavailable" >&2\n  exit 1\nfi\nif [ "$1" = "convert" ]; then',
    );
    const tools = fakeTools(dir, dmgTools({ hdiutil: flaky, codesign: codesignShim({ entitlements }) }));
    const out = run(["mise-tasks/release/dmg", "--", app, "1.2.3", "--adhoc"], {
      env: dmgEnv(dir, tools),
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    const converts = calls.flatMap((l, i) => (l.startsWith("hdiutil convert ") ? [i] : []));
    expect(converts.length, calls.join("\n")).toBe(2);
    const force = calls.findIndex((l) => l === "hdiutil detach -force /dev/disk9");
    expect(force, calls.join("\n")).toBeGreaterThan(converts[0]);
    expect(force).toBeLessThan(converts[1]);
    expect(calls.some((l) => l.startsWith("codesign "))).toBe(true);
  });

  test("dmg_falls_back_to_the_plain_window_when_the_background_fails", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const tools = fakeTools(
      dir,
      dmgTools({ codesign: codesignShim({ entitlements }), osascript: "exit 1\n" }),
    );
    const out = run(["mise-tasks/release/dmg", "--", app, "0.0.0", "--adhoc"], {
      env: dmgEnv(dir, tools),
    });
    expect(out.code, out.stderr).toBe(0);
    expect(out.stderr).toContain("could not draw the dmg background");
    const calls = tools.calls();
    expect(calls).toContain("stage: Applications Parla.app");
    expect(calls.some((l) => l.startsWith("hdiutil attach "))).toBe(false);
    expect(calls.some((l) => l.startsWith("hdiutil convert "))).toBe(true);
    expect(existsSync(join(dir, "assets", "Parla-0.0.0-macos-universal.dmg"))).toBe(true);
  });

  test("dmg names the image after its variant: arm64, x86_64 or universal by default", () => {
    for (const [variant, name] of [
      [undefined, "universal"],
      ["universal", "universal"],
      ["arm64", "arm64"],
      ["x86_64", "x86_64"],
    ] as const) {
      const dir = makeTemp("parla-sign-");
      const app = makeApp(dir);
      const tools = fakeTools(dir, dmgTools({ codesign: codesignShim({ entitlements }) }));
      const args = ["mise-tasks/release/dmg", "--", app, "1.2.3", ...(variant ? ["--variant", variant] : []), "--adhoc"];
      const out = run(args, { env: dmgEnv(dir, tools) });
      expect(out.code, out.stderr).toBe(0);
      expect(existsSync(join(dir, "assets", `Parla-1.2.3-macos-${name}.dmg`)), `${variant}`).toBe(true);
      expect(out.stdout).toContain(`Parla-1.2.3-macos-${name}.dmg`);
    }
  });

  test("dmg rejects an unknown variant", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const out = run(["mise-tasks/release/dmg", "--", app, "1.2.3", "--variant", "ppc", "--adhoc"], {
      env: noSigningSecrets,
    });
    expect(out.code).toBe(2);
    expect(out.stderr).toContain("unknown variant");
  });

  test("dmg_layout_can_be_turned_off", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const tools = fakeTools(dir, dmgTools({ codesign: codesignShim({ entitlements }) }));
    const out = run(["mise-tasks/release/dmg", "--", app, "0.0.0", "--adhoc"], {
      env: { ...dmgEnv(dir, tools), PARLA_DMG_LAYOUT: "0" },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls.some((l) => l.startsWith("osascript "))).toBe(false);
    expect(calls).toContain("stage: Applications Parla.app");
  });

  test("dmg rejects a missing app bundle", () => {
    const dir = makeTemp("parla-sign-");
    const out = run(
      ["mise-tasks/release/dmg", "--", join(dir, "Missing.app"), "0.0.0", "--adhoc"],
      { env: { ...noSigningSecrets, PARLA_RELEASE_ASSETS: join(dir, "assets") } },
    );
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("app bundle not found");
  });
});

describe("release task argument validation", () => {
  test("sign, dmg and verify require exactly one mode flag", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const identity = join(dir, "identity");
    writeFileSync(identity, "0123456789ABCDEF0123456789ABCDEF01234567\n");
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const env = { ...noSigningSecrets, PARLA_RELEASE_ASSETS: join(dir, "assets") };

    for (const args of [
      ["mise-tasks/release/sign", "--", app],
      ["mise-tasks/release/dmg", "--", app, "0.0.0"],
      ["mise-tasks/release/verify", "--", app, dmg],
      ["mise-tasks/release/sign", "--", app, "--adhoc", "--identity-file", identity],
      ["mise-tasks/release/dmg", "--", app, "0.0.0", "--adhoc", "--identity-file", identity],
      ["mise-tasks/release/verify", "--", app, dmg, "--adhoc", "--self-signed", "abc"],
    ]) {
      const out = run(args, { env });
      expect(out.code, args.join(" ")).toBe(2);
      expect(out.stdout + out.stderr).toContain("usage:");
    }
  });
});

describe("release tasks never print signing secrets", () => {
  test("keychain, sign, dmg, verify, sums and cleanup keep secrets off stdout and stderr", () => {
    const cert = selfSignedCert();
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    addCallHelper(app);
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const sha1 = "0123456789ABCDEF0123456789ABCDEF01234567";
    const tools = fakeTools(dir, {
      codesign: codesignShim({
        entitlements,
        requirement: `designated => certificate leaf = H"${sha1}"`,
      }),
      security: securityShim(),
      ...dmgTools(),
      otool: otoolShim(["/usr/lib/libSystem.B.dylib"]),
      xcrun: noopShim,
      spctl: noopShim,
    });
    const identity = join(rt, "parla-signing-identity");
    writeFileSync(identity, `${sha1}\n`);
    const env = {
      ...tools.env,
      PARLA_SIGNING_MODE: "self-signed",
      RUNNER_TEMP: rt,
      PARLA_RELEASE_ASSETS: join(dir, "assets"),
      MACOS_SELF_SIGNED_P12: cert.p12,
      MACOS_SELF_SIGNED_PASSWORD: cert.password,
    };
    const dmg = join(dir, "fake.dmg");
    const sumsFile = join(dir, "f.txt");
    writeFileSync(dmg, "dmg");
    writeFileSync(sumsFile, "x");
    const tasks: string[][] = [
      ["mise-tasks/release/keychain"],
      ["mise-tasks/release/sign", "--", app, "--identity-file", identity],
      ["mise-tasks/release/dmg", "--", app, "0.0.0", "--identity-file", identity],
      ["mise-tasks/release/verify", "--", app, dmg, "--self-signed", sha1],
      ["mise-tasks/release/sums", "--", sumsFile],
      ["mise-tasks/release/cleanup"],
    ];
    for (const args of tasks) {
      const out = run(args, { env });
      expect(out.code, `${args.join(" ")}: ${out.stderr}`).toBe(0);
      const combined = out.stdout + out.stderr;
      expect(combined, `${args.join(" ")} leaked the p12`).not.toContain(cert.p12);
      expect(combined, `${args.join(" ")} leaked the password`).not.toContain(cert.password);
    }
  });
});

describe("release keychain task", () => {
  test("keychain imports the p12, writes the SHA-1 and prepends the search list", () => {
    const cert = selfSignedCert();
    const dir = makeTemp("parla-sign-");
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const tools = fakeTools(dir, {
      security: securityShim({
        keychains: ["/Users/test/Library/Keychains/login.keychain-db"],
      }),
    });
    const out = run(["mise-tasks/release/keychain"], {
      env: {
        ...noSigningSecrets,
        ...tools.env,
        PARLA_SIGNING_MODE: "self-signed",
        RUNNER_TEMP: rt,
        MACOS_SELF_SIGNED_P12: cert.p12,
        MACOS_SELF_SIGNED_PASSWORD: cert.password,
      },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    const keychain = `${rt}/parla-signing.keychain-db`;
    const p12 = `${rt}/cert.p12`;

    const create = calls.find((l) => l.startsWith("security create-keychain "));
    const unlock = calls.find((l) => l.startsWith("security unlock-keychain "));
    const partition = calls.find((l) => l.startsWith("security set-key-partition-list "));
    expect(create).toBeDefined();
    expect(create).toContain(keychain);
    expect(unlock).toBeDefined();
    // create and unlock share the generated keychain password.
    expect(create!.split(" ")[3]).toBe(unlock!.split(" ")[3]);
    expect(partition).toContain("-S apple-tool:,apple: -s");
    expect(partition!.split(" ")[6]).toBe(create!.split(" ")[3]);
    expect(calls).toContain(
      `security set-keychain-settings -lut 21600 ${keychain}`,
    );

    const imported = calls.find((l) => l.startsWith("security import "));
    expect(imported).toContain(`${p12} -k ${keychain}`);
    expect(imported).toContain(`-P ${cert.password}`);
    expect(imported).toContain("-T /usr/bin/codesign");
    expect(imported).toContain("-T /usr/bin/security");
    // The decoded p12 existed at import time and was gone before the partition list.
    expect(calls).toContain("import-p12: present");
    expect(calls).toContain("partition-list-p12: missing");

    expect(calls).toContain(
      `security list-keychains -d user -s ${keychain} /Users/test/Library/Keychains/login.keychain-db`,
    );
    expect(calls.some((l) => l.startsWith("default-keychain"))).toBe(false);

    expect(readFileSync(`${rt}/parla-signing-identity`, "utf8")).toMatch(/^[0-9A-F]{40}\n$/);
    expect(existsSync(p12)).toBe(false);
    expect(out.stdout + out.stderr).not.toContain(cert.p12);
    expect(out.stdout + out.stderr).not.toContain(cert.password);
  });

  test("keychain_adhoc_does_nothing", () => {
    const out = run(["mise-tasks/release/keychain"], {
      env: { ...noSigningSecrets, PARLA_SIGNING_MODE: "adhoc", RUNNER_TEMP: undefined },
    });
    expect(out.code).toBe(0);
    expect(out.stdout + out.stderr).toBe("");
  });

  test("keychain rejects an unknown signing mode", () => {
    const out = run(["mise-tasks/release/keychain"], {
      env: { ...noSigningSecrets, PARLA_SIGNING_MODE: "developer", RUNNER_TEMP: undefined },
    });
    expect(out.code).toBe(2);
    expect(out.stdout + out.stderr).toContain("invalid PARLA_SIGNING_MODE");
  });

  test("keychain restores the search list preserving paths with spaces", () => {
    const dir = makeTemp("parla-sign-");
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const tools = fakeTools(dir, {
      security: securityShim({
        keychains: [
          "/Users/test/Library/Keychains/login.keychain-db",
          "/Library/Keychains/With Space/System.keychain",
        ],
      }),
    });
    const cert = selfSignedCert();
    const out = run(["mise-tasks/release/keychain"], {
      env: {
        ...tools.env,
        PARLA_SIGNING_MODE: "self-signed",
        RUNNER_TEMP: rt,
        MACOS_SELF_SIGNED_P12: cert.p12,
        MACOS_SELF_SIGNED_PASSWORD: cert.password,
      },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(
      calls.find((l) => l.startsWith("security list-keychains -d user -s ")),
    ).toBe(
      `security list-keychains -d user -s ${rt}/parla-signing.keychain-db` +
        " /Users/test/Library/Keychains/login.keychain-db" +
        " /Library/Keychains/With Space/System.keychain",
    );
    expect(calls.some((l) => l.startsWith("default-keychain"))).toBe(false);
    expect(readFileSync(join(rt, "parla-signing-identity"), "utf8")).toMatch(/^[0-9A-F]{40}\n$/);
    expect(existsSync(join(rt, "cert.p12"))).toBe(false);
  });
});

describe("release cleanup task", () => {
  test("deletes the temporary keychain, identity and p12", () => {
    const dir = makeTemp("parla-cleanup-");
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const keychain = join(rt, "parla-signing.keychain-db");
    const identity = join(rt, "parla-signing-identity");
    const p12 = join(rt, "cert.p12");
    writeFileSync(keychain, "keychain");
    writeFileSync(identity, "sha1");
    writeFileSync(p12, "p12");
    const tools = fakeTools(dir, {
      security: `if [ "$1" = "delete-keychain" ]; then rm -f "$2"; fi
exit 0
`,
    });
    const out = run(["mise-tasks/release/cleanup"], {
      env: { ...tools.env, RUNNER_TEMP: rt },
    });
    expect(out.code, out.stderr).toBe(0);
    expect(tools.calls()).toContain(`security delete-keychain ${keychain}`);
    expect(existsSync(keychain)).toBe(false);
    expect(existsSync(identity)).toBe(false);
    expect(existsSync(p12)).toBe(false);
  });

  test("cleanup rejects an unknown argument", () => {
    const out = run(["mise-tasks/release/cleanup", "--nope"], {
      env: { RUNNER_TEMP: "/tmp" },
    });
    expect(out.code).toBe(2);
    expect(out.stderr).toContain("unknown argument");
  });
});

describe("release verify task", () => {
  function verifyTools(
    dir: string,
    opts: {
      requirement?: string;
      flags?: string;
      deps?: string[];
      entitlements?: string;
      helperEntitlements?: string;
      helperFlags?: string;
    } = {},
  ) {
    return fakeTools(dir, {
      codesign: codesignShim({
        entitlements: opts.entitlements ?? entitlements,
        requirement: opts.requirement,
        flags: opts.flags,
        helperEntitlements: opts.helperEntitlements,
        helperFlags: opts.helperFlags,
      }),
      otool: otoolShim(opts.deps ?? ["/usr/lib/libSystem.B.dylib"]),
      xcrun: noopShim,
      spctl: noopShim,
    });
  }

  test("verify_self_signed_checks_the_requirement_and_library_dependencies", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const sha1 = "0123456789ABCDEF0123456789ABCDEF01234567";
    const tools = verifyTools(dir, {
      requirement: `designated => certificate leaf = H"${sha1}"`,
    });
    const out = run(
      ["mise-tasks/release/verify", "--", app, dmg, "--self-signed", sha1.toLowerCase()],
      { env: tools.env },
    );
    expect(out.code, out.stderr).toBe(0);
    expect(out.stdout).toContain("verify: ok");
    const calls = tools.calls();
    expect(calls).toContain(`codesign --verify --strict --deep ${app}`);
    expect(calls).toContain(`codesign --verify --strict --deep ${dmg}`);
    expect(calls).toContain(`codesign -d --entitlements :- ${app}`);
    expect(calls).toContain(`codesign -dv ${app}`);
    expect(calls).toContain(`codesign -d -r- ${app}`);
    expect(calls).toContain(`otool -L ${app}/Contents/MacOS/Parla`);
    expect(calls.some((l) => l.startsWith("spctl "))).toBe(false);
    expect(calls.some((l) => l.startsWith("xcrun "))).toBe(false);
  });

  test("verify_adhoc_skips_the_requirement_and_dependency_checks", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const tools = verifyTools(dir);
    const out = run(["mise-tasks/release/verify", "--", app, dmg, "--adhoc"], {
      env: tools.env,
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls).toContain(`codesign --verify --strict --deep ${app}`);
    expect(calls).toContain(`codesign --verify --strict --deep ${dmg}`);
    expect(calls.some((l) => l.includes("-d -r-"))).toBe(false);
    expect(calls.some((l) => l.startsWith("otool "))).toBe(false);
    expect(calls.some((l) => l.startsWith("spctl "))).toBe(false);
    expect(calls.some((l) => l.startsWith("xcrun "))).toBe(false);
  });

  test("verify_self_signed_rejects_a_requirement_without_the_leaf_hash", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const tools = verifyTools(dir, { requirement: 'designated => identifier "com.justparla.parla"' });
    const out = run(
      ["mise-tasks/release/verify", "--", app, dmg, "--self-signed", "0123456789abcdef0123456789abcdef01234567"],
      { env: tools.env },
    );
    expect(out.code).not.toBe(0);
    expect(out.stdout + out.stderr).toMatch(/certificate leaf/i);
  });

  test("verify_self_signed_rejects_external_dependencies", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const sha1 = "0123456789ABCDEF0123456789ABCDEF01234567";
    const tools = verifyTools(dir, {
      requirement: `designated => certificate leaf = H"${sha1}"`,
      deps: ["/opt/homebrew/lib/libparla_bad.dylib"],
    });
    const out = run(
      ["mise-tasks/release/verify", "--", app, dmg, "--self-signed", sha1],
      { env: tools.env },
    );
    expect(out.code).not.toBe(0);
    expect(out.stdout + out.stderr).toContain("/opt/homebrew/lib/libparla_bad.dylib");
  });

  test("verify_rejects_runtime_only_in_path", () => {
    const dir = makeTemp("parla-verify-");
    const app = join(dir, "Parla.app");
    const dmg = join(dir, "Parla.dmg");
    mkdirSync(app, { recursive: true });
    writeFileSync(dmg, "dmg");
    const tools = verifyTools(dir, {
      flags: [
        "Executable=/tmp/runtime/Parla.app/Contents/MacOS/Parla",
        "Identifier=com.justparla.parla",
        "Format=app bundle with Mach-O thin (arm64)",
        "CodeDirectory v=20400 size=1 flags=0x0(none) hashes=1+0 location=embedded",
      ].join("\n"),
    });
    const out = run(["mise-tasks/release/verify", "--", app, dmg, "--adhoc"], {
      env: tools.env,
    });
    expect(out.code).not.toBe(0);
    expect(out.stdout + out.stderr).toMatch(/hardened runtime/);
  });

  test("verify_rejects_get_task_allow", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const ent = join(dir, "bad.entitlements");
    writeFileSync(
      ent,
      `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>`,
    );
    const tools = verifyTools(dir, { entitlements: ent });
    const out = run(["mise-tasks/release/verify", "--", app, dmg, "--adhoc"], {
      env: tools.env,
    });
    expect(out.code).not.toBe(0);
    expect(out.stdout + out.stderr).toMatch(/get-task-allow/);
  });

  const leaf = "0123456789ABCDEF0123456789ABCDEF01234567";
  for (const mode of [["--adhoc"], ["--self-signed", leaf]]) {
    const verifyHelper = (opts: Parameters<typeof verifyTools>[1], prepare: (app: string) => void) => {
      const dir = makeTemp("parla-verify-");
      const app = makeApp(dir);
      prepare(app);
      const dmg = join(dir, "Parla.dmg");
      writeFileSync(dmg, "dmg");
      const tools = verifyTools(dir, { requirement: `designated => certificate leaf = H"${leaf}"`, ...opts });
      return run(["mise-tasks/release/verify", "--", app, dmg, ...mode], {
        env: { ...noSigningSecrets, ...tools.env },
      });
    };

    test(`verify ${mode[0]} rejects a bundle without the call helper`, () => {
      const out = verifyHelper({}, () => {});
      expect(out.code, out.stdout).toBe(1);
      expect(out.stderr).toContain("call helper is missing");
    });

    test(`verify ${mode[0]} rejects a call helper without the hardened runtime`, () => {
      const flags = "CodeDirectory v=20400 size=1 flags=0x2(adhoc) hashes=1+0 location=embedded";
      const out = verifyHelper({ helperFlags: flags }, addCallHelper);
      expect(out.code, out.stdout).toBe(1);
      expect(out.stderr).toContain("hardened runtime flag is not set on the call helper");
    });

    test(`verify ${mode[0]} rejects a call helper with entitlements`, () => {
      const out = verifyHelper({ helperEntitlements: entitlements }, addCallHelper);
      expect(out.code, out.stdout).toBe(1);
      expect(out.stderr).toContain("the call helper has entitlements");
    });
  }
});

describe("release sums task", () => {
  test("sums format matches shasum -c", () => {
    const dir = makeTemp("parla-sums-");
    const a = join(dir, "a.txt");
    const b = join(dir, "b.bin");
    writeFileSync(a, "hello");
    writeFileSync(b, Buffer.from([0, 1, 2, 3]));
    const out = run([join(root, "mise-tasks/release/sums"), "--", a, b], { cwd: dir });
    expect(out.code, out.stderr).toBe(0);
    const sumsPath = join(dir, "SHA256SUMS");
    const sums = readFileSync(sumsPath, "utf8");
    // shasum -a 256 format: "<hash>  <filename>" (two spaces)
    for (const line of sums.trim().split("\n")) {
      expect(line).toMatch(/^[0-9a-f]{64}  .+/);
    }
    const check = Bun.spawnSync(["shasum", "-a", "256", "-c", "SHA256SUMS"], {
      cwd: dir,
      stdout: "pipe",
      stderr: "pipe",
    });
    expect(check.exitCode).toBe(0);
  });

  test("sums hashes basenames so verification works in asset dir", () => {
    const dir = makeTemp("parla-sums-");
    const assetDir = join(dir, "assets");
    const other = join(dir, "other");
    mkdirSync(assetDir, { recursive: true });
    mkdirSync(other, { recursive: true });
    const a = join(assetDir, "a.txt");
    const b = join(assetDir, "b.bin");
    writeFileSync(a, "hello");
    writeFileSync(b, Buffer.from([0, 1, 2, 3]));
    const out = run([join(root, "mise-tasks/release/sums"), "--", a, b], { cwd: other });
    expect(out.code, out.stderr).toBe(0);
    expect(out.stdout).toContain(`wrote ${assetDir}/SHA256SUMS`);
    const sums = readFileSync(join(assetDir, "SHA256SUMS"), "utf8");
    expect(sums).toContain("  a.txt\n");
    expect(sums).toContain("  b.bin\n");
    expect(sums).not.toContain(assetDir);
    const check = Bun.spawnSync(["shasum", "-a", "256", "-c", "--ignore-missing", "SHA256SUMS"], {
      cwd: assetDir,
      stdout: "pipe",
      stderr: "pipe",
    });
    expect(check.exitCode).toBe(0);
  });

  test("sums requires at least one file", () => {
    const dir = makeTemp("parla-sums-");
    const out = run([join(root, "mise-tasks/release/sums"), "--"], { cwd: dir });
    expect(out.code).toBe(2);
    expect(out.stderr).toContain("usage:");
  });

  test("sums rejects files from different directories", () => {
    const dir = makeTemp("parla-sums-");
    const one = join(dir, "one");
    const two = join(dir, "two");
    mkdirSync(one, { recursive: true });
    mkdirSync(two, { recursive: true });
    const a = join(one, "a.txt");
    const b = join(two, "b.txt");
    writeFileSync(a, "a");
    writeFileSync(b, "b");
    const out = run([join(root, "mise-tasks/release/sums"), "--", a, b], { cwd: dir });
    expect(out.code).toBe(2);
    expect(out.stderr).toContain("share one directory");
    expect(existsSync(join(one, "SHA256SUMS"))).toBe(false);
  });
});

describe("release update-sign", () => {
  /** A minimal Parla.app whose binary optionally embeds the update public key. */
  function makeUpdateApp(dir: string, key = "no update key here\n") {
    const macos = join(dir, "Parla.app", "Contents", "MacOS");
    mkdirSync(macos, { recursive: true });
    writeFileSync(join(macos, "parla"), key);
    return join(dir, "Parla.app");
  }

  function minisignPath() {
    const p = Bun.which("minisign");
    if (!p) {
      throw new Error("minisign is not installed; run `mise install` first");
    }
    return p;
  }

  function makeKeyPair(dir: string) {
    const pub = join(dir, "key.pub");
    const key = join(dir, "key.key");
    const gen = Bun.spawnSync([minisignPath(), "-G", "-E", "-W", "-p", pub, "-s", key, "-f"], {
      cwd: dir,
      stdout: "pipe",
      stderr: "pipe",
    });
    expect(gen.exitCode).toBe(0);
    return {
      secret: readFileSync(key, "utf8"),
      publicKey: readFileSync(pub, "utf8").trim().split("\n")[1],
    };
  }

  test("no secret exits 0, warns, and writes no .minisig", () => {
    const dir = makeTemp("parla-update-sign-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg");
    const app = makeUpdateApp(dir);
    const summary = join(dir, "summary.md");
    writeFileSync(summary, "");
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3", app], {
      env: {
        PARLA_UPDATE_SECRET_KEY: "",
        PARLA_UPDATE_PUBLIC_KEY: "",
        GITHUB_STEP_SUMMARY: summary,
      },
    });
    expect(out.code).toBe(0);
    expect(out.stderr).toContain("download link only");
    expect(existsSync(join(dir, "Parla-1.2.3-macos-universal.dmg.minisig"))).toBe(false);
    expect(readFileSync(summary, "utf8")).toContain("download link only");
  });

  test("secret without public key exits 1", () => {
    const dir = makeTemp("parla-update-sign-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg");
    const app = makeUpdateApp(dir);
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3", app], {
      env: { PARLA_UPDATE_SECRET_KEY: "some-key", PARLA_UPDATE_PUBLIC_KEY: "" },
    });
    expect(out.code).toBe(1);
    expect(existsSync(join(dir, "Parla-1.2.3-macos-universal.dmg.minisig"))).toBe(false);
  });

  test("signs when the app embeds the public key", () => {
    const dir = makeTemp("parla-update-sign-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg payload");
    const tools = minisignShim(dir, "parla 1.2.3 Parla-1.2.3-macos-universal.dmg");
    const app = makeUpdateApp(dir, "compiled in: public-key\n");
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3", app], {
      env: {
        ...tools.env,
        PARLA_UPDATE_SECRET_KEY: "secret-key",
        PARLA_UPDATE_PUBLIC_KEY: "public-key",
      },
    });
    expect(out.code, out.stderr).toBe(0);
    expect(existsSync(`${dmg}.minisig`)).toBe(true);
  });

  test("fails when the app does not embed the public key", () => {
    const dir = makeTemp("parla-update-sign-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg payload");
    const tools = minisignShim(dir, "parla 1.2.3 Parla-1.2.3-macos-universal.dmg");
    const app = makeUpdateApp(dir, "no key here\n");
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3", app], {
      env: {
        ...tools.env,
        PARLA_UPDATE_SECRET_KEY: "secret-key",
        PARLA_UPDATE_PUBLIC_KEY: "public-key",
      },
    });
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("does not embed PARLA_UPDATE_PUBLIC_KEY");
    expect(existsSync(`${dmg}.minisig`)).toBe(false);
    expect(tools.calls().some((l) => l.startsWith("minisign -S "))).toBe(false);
  });

  test("real run signs, verifies, and never prints the secret key", () => {
    const dir = makeTemp("parla-update-sign-");
    const { secret, publicKey } = makeKeyPair(dir);
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg payload");
    const app = makeUpdateApp(dir, `compiled in: ${publicKey}\n`);
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3", app], {
      env: { PARLA_UPDATE_SECRET_KEY: secret, PARLA_UPDATE_PUBLIC_KEY: publicKey },
    });
    expect(out.code, out.stderr).toBe(0);
    const sig = join(dir, "Parla-1.2.3-macos-universal.dmg.minisig");
    expect(existsSync(sig)).toBe(true);
    const verify = Bun.spawnSync([minisignPath(), "-V", "-P", publicKey, "-m", dmg, "-x", sig], {
      cwd: dir,
      stdout: "pipe",
      stderr: "pipe",
    });
    expect(verify.exitCode).toBe(0);
    const sigText = readFileSync(sig, "utf8");
    expect(sigText).toContain("trusted comment: parla 1.2.3 Parla-1.2.3-macos-universal.dmg\n");
    const combined = out.stdout + out.stderr;
    expect(combined).not.toContain(secret.trim().split("\n")[1]);
  });

  test("a wrong public key fails and leaves no .minisig", () => {
    const dir = makeTemp("parla-update-sign-");
    const { secret } = makeKeyPair(dir);
    const wrongPub = join(dir, "wrong.pub");
    const wrongKey = join(dir, "wrong.key");
    const gen = Bun.spawnSync([minisignPath(), "-G", "-E", "-W", "-p", wrongPub, "-s", wrongKey, "-f"], {
      cwd: dir,
      stdout: "pipe",
      stderr: "pipe",
    });
    expect(gen.exitCode).toBe(0);
    const wrongPublicKey = readFileSync(wrongPub, "utf8").trim().split("\n")[1];
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg payload");
    const app = makeUpdateApp(dir, `compiled in: ${wrongPublicKey}\n`);
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3", app], {
      env: { PARLA_UPDATE_SECRET_KEY: secret, PARLA_UPDATE_PUBLIC_KEY: wrongPublicKey },
    });
    expect(out.code).toBe(1);
    expect(existsSync(join(dir, "Parla-1.2.3-macos-universal.dmg.minisig"))).toBe(false);
  });

  function minisignShim(dir: string, trustedComment: string) {
    const observedKey = join(dir, "observed-key");
    return fakeTools(dir, {
      minisign: `if [ "$1" = "-S" ]; then
  key=
  out=
  prev=
  for a in "$@"; do
    [ "$prev" = "-s" ] && key=$a
    [ "$prev" = "-x" ] && out=$a
    prev=$a
  done
  cat "$key" > ${sh(observedKey)}
  printf 'untrusted comment: signature\\n' > "$out"
  exit 0
fi
if [ "$1" = "-V" ]; then
  printf '%s\\n' ${sh(`Trusted comment: ${trustedComment}`)}
  exit 0
fi
exit 0
`,
    });
  }

  test("logs the sign and verify commands with the expected trusted comment", () => {
    const dir = makeTemp("parla-update-sign-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg payload");
    const tools = minisignShim(dir, "parla 1.2.3 Parla-1.2.3-macos-universal.dmg");
    const app = makeUpdateApp(dir, "compiled in: public-key\n");
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3", app], {
      env: {
        ...tools.env,
        PARLA_UPDATE_SECRET_KEY: "secret-key",
        PARLA_UPDATE_PUBLIC_KEY: "public-key",
      },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    const sign = calls.find((l) => l.startsWith("minisign -S "));
    expect(sign).toMatch(
      /^minisign -S -s \S+ -m .*Parla-1\.2\.3-macos-universal\.dmg -x .*\.minisig -t parla 1\.2\.3 Parla-1\.2\.3-macos-universal\.dmg -c Parla 1\.2\.3$/,
    );
    expect(calls).toContain(
      `minisign -V -P public-key -m ${dmg} -x ${dmg}.minisig`,
    );
    expect(readFileSync(join(dir, "observed-key"), "utf8")).toBe("secret-key");
    expect(existsSync(`${dmg}.minisig`)).toBe(true);
    expect(out.stdout + out.stderr).not.toContain("secret-key");
  });

  test("a trusted comment mismatch fails and removes the signature", () => {
    const dir = makeTemp("parla-update-sign-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg payload");
    const tools = minisignShim(dir, "parla 9.9.9 other.dmg");
    const app = makeUpdateApp(dir, "compiled in: public-key\n");
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3", app], {
      env: {
        ...tools.env,
        PARLA_UPDATE_SECRET_KEY: "secret-key",
        PARLA_UPDATE_PUBLIC_KEY: "public-key",
      },
    });
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("trusted comment mismatch");
    expect(existsSync(`${dmg}.minisig`)).toBe(false);
  });

  test("a dmg needs the app, to check that it embeds the public key", () => {
    const dir = makeTemp("parla-update-sign-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg payload");
    const tools = minisignShim(dir, "parla 1.2.3 Parla-1.2.3-macos-universal.dmg");
    const out = run(["mise-tasks/release/update-sign", "--", dmg, "1.2.3"], {
      env: { ...tools.env, PARLA_UPDATE_SECRET_KEY: "secret-key", PARLA_UPDATE_PUBLIC_KEY: "public-key" },
    });
    expect(out.code).toBe(2);
    expect(out.stderr).toContain("usage:");
    expect(tools.calls()).toEqual([]);
  });

  test("the key file is private and removed after signing", () => {
    const dir = makeTemp("parla-update-sign-");
    const tmp = join(dir, "tmp");
    mkdirSync(tmp);
    const pkg = join(dir, "Parla-1.2.3-linux-x86_64.deb");
    writeFileSync(pkg, "deb payload");
    const mode = join(dir, "observed-mode");
    const tools = fakeTools(dir, {
      minisign: `if [ "$1" = "-S" ]; then
  key= out= prev=
  for a in "$@"; do
    [ "$prev" = "-s" ] && key=$a
    [ "$prev" = "-x" ] && out=$a
    prev=$a
  done
  ls -l "$key" | cut -c1-10 > ${sh(mode)}
  printf 'untrusted comment: signature\\n' > "$out"
  exit 0
fi
printf '%s\\n' 'Trusted comment: parla 1.2.3 Parla-1.2.3-linux-x86_64.deb'
`,
    });
    const out = run(["mise-tasks/release/update-sign", "--", pkg, "1.2.3"], {
      env: { ...tools.env, TMPDIR: tmp, PARLA_UPDATE_SECRET_KEY: "secret-key", PARLA_UPDATE_PUBLIC_KEY: "public-key" },
    });
    expect(out.code, out.stderr).toBe(0);
    expect(readFileSync(mode, "utf8").trim()).toBe("-rw-------");
    expect(readdirSync(tmp)).toEqual([]);
  });
});

describe("release package-sign", () => {
  function minisign() {
    const p = Bun.which("minisign");
    if (!p) throw new Error("minisign is not installed; run `mise install` first");
    return p;
  }

  function keyPair(dir: string) {
    const pub = join(dir, "key.pub");
    const key = join(dir, "key.key");
    const gen = Bun.spawnSync([minisign(), "-G", "-E", "-W", "-p", pub, "-s", key, "-f"], { stdout: "pipe", stderr: "pipe" });
    expect(gen.exitCode).toBe(0);
    return { secret: readFileSync(key, "utf8"), publicKey: readFileSync(pub, "utf8").trim().split("\n")[1] };
  }

  const packages = [
    "Parla-1.2.3-linux-x86_64.deb",
    "Parla-1.2.3-linux-x86_64.AppImage",
    "Parla-1.2.3-linux-arm64.deb",
    "Parla-1.2.3-linux-arm64.AppImage",
    "Parla-1.2.3-windows-x86_64-setup.exe",
    "Parla-1.2.3-windows-arm64-setup.exe",
  ];
  const others = ["Parla-1.2.3-x86_64-unknown-linux-gnu.cdx.json", "Parla-9.9.9-linux-x86_64.deb", "notes.txt"];

  function assets(dir: string) {
    const d = join(dir, "assets");
    mkdirSync(d);
    for (const f of [...packages, ...others]) writeFileSync(join(d, f), `payload of ${f}`);
    return d;
  }

  test("signs every Linux and Windows package of the version, and nothing else", () => {
    const dir = makeTemp("parla-package-sign-");
    const tmp = join(dir, "tmp");
    mkdirSync(tmp);
    const { secret, publicKey } = keyPair(dir);
    const d = assets(dir);
    const out = run(["mise-tasks/release/package-sign", "--", d, "1.2.3"], {
      env: { TMPDIR: tmp, PARLA_UPDATE_SECRET_KEY: secret, PARLA_UPDATE_PUBLIC_KEY: publicKey },
    });
    expect(out.code, out.stderr).toBe(0);
    for (const f of packages) {
      const sig = join(d, `${f}.minisig`);
      expect(existsSync(sig), f).toBe(true);
      const v = Bun.spawnSync([minisign(), "-V", "-P", publicKey, "-m", join(d, f), "-x", sig], { stdout: "pipe", stderr: "pipe" });
      expect(v.exitCode, f).toBe(0);
      expect(new TextDecoder().decode(v.stdout), f).toContain(`Trusted comment: parla 1.2.3 ${f}`);
    }
    for (const f of others) expect(existsSync(join(d, `${f}.minisig`)), f).toBe(false);
    expect(out.stdout).toContain("signed 6 packages");
    expect(out.stdout + out.stderr).not.toContain(secret.trim().split("\n")[1]);
    expect(readdirSync(tmp)).toEqual([]);
  });

  test("without a version it signs every package with the version in its name", () => {
    const dir = makeTemp("parla-package-sign-");
    const { secret, publicKey } = keyPair(dir);
    const d = assets(dir);
    const out = run(["mise-tasks/release/package-sign", "--", d], {
      env: { PARLA_UPDATE_SECRET_KEY: secret, PARLA_UPDATE_PUBLIC_KEY: publicKey },
    });
    expect(out.code, out.stderr).toBe(0);
    expect(out.stdout).toContain("signed 7 packages");
    const old = "Parla-9.9.9-linux-x86_64.deb";
    expect(readFileSync(join(d, `${old}.minisig`), "utf8")).toContain(`trusted comment: parla 9.9.9 ${old}\n`);
    expect(readFileSync(join(d, `${packages[4]}.minisig`), "utf8")).toContain(`trusted comment: parla 1.2.3 ${packages[4]}\n`);
  });

  test("a signature of one package does not verify another", () => {
    const dir = makeTemp("parla-package-sign-");
    const { secret, publicKey } = keyPair(dir);
    const d = assets(dir);
    const out = run(["mise-tasks/release/package-sign", "--", d, "1.2.3"], {
      env: { PARLA_UPDATE_SECRET_KEY: secret, PARLA_UPDATE_PUBLIC_KEY: publicKey },
    });
    expect(out.code, out.stderr).toBe(0);
    const v = Bun.spawnSync(
      [minisign(), "-V", "-P", publicKey, "-m", join(d, packages[0]), "-x", join(d, `${packages[1]}.minisig`)],
      { stdout: "pipe", stderr: "pipe" },
    );
    expect(v.exitCode).not.toBe(0);
  });

  test("without the secret key it signs nothing and says so", () => {
    const dir = makeTemp("parla-package-sign-");
    const d = assets(dir);
    const out = run(["mise-tasks/release/package-sign", "--", d, "1.2.3"], {
      env: { PARLA_UPDATE_SECRET_KEY: "", PARLA_UPDATE_PUBLIC_KEY: "" },
    });
    expect(out.code).toBe(0);
    expect(out.stderr).toContain("no update signing key");
    expect(readdirSync(d).filter((f) => f.endsWith(".minisig"))).toEqual([]);
  });

  test("with no packages it exits 0 and says so", () => {
    const dir = makeTemp("parla-package-sign-");
    const d = join(dir, "empty");
    mkdirSync(d);
    const out = run(["mise-tasks/release/package-sign", "--", d, "1.2.3"], {
      env: { PARLA_UPDATE_SECRET_KEY: "x", PARLA_UPDATE_PUBLIC_KEY: "y" },
    });
    expect(out.code, out.stderr).toBe(0);
    expect(out.stdout).toContain("no Linux or Windows packages");
  });

  test("a wrong public key fails the run", () => {
    const dir = makeTemp("parla-package-sign-");
    const { secret } = keyPair(dir);
    const other = keyPair(makeTemp("parla-package-sign-other-"));
    const d = assets(dir);
    const out = run(["mise-tasks/release/package-sign", "--", d, "1.2.3"], {
      env: { PARLA_UPDATE_SECRET_KEY: secret, PARLA_UPDATE_PUBLIC_KEY: other.publicKey },
    });
    expect(out.code).toBe(1);
  });
});

// ---- Developer ID signing and notarization -------------------------------

/** Escapes a string for a RegExp. */
function re(value: string) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * xcrun with notarytool and stapler. `submit` records whether the key file it
 * was handed holds the expected key and is private, then reports `status`.
 */
function xcrunShim(dir: string, status: string, submitExit = 0): string {
  const expected = join(dir, "expected.p8");
  writeFileSync(expected, notarySecrets.NOTARY_KEY_P8);
  return `if [ "$1" = "notarytool" ] && [ "$2" = "submit" ]; then
  key=
  prev=
  for a in "$@"; do
    [ "$prev" = "--key" ] && key=$a
    prev=$a
  done
  if cmp -s "$key" ${sh(expected)}; then echo "key-content: match"; else echo "key-content: mismatch"; fi >> "$LOG"
  printf 'key-mode: %s\\n' "$(ls -l "$key" | cut -c1-10)" >> "$LOG"
  printf 'key-path: %s\\n' "$key" >> "$LOG"
  printf 'Conducting pre-submission checks and initiating connection to the Apple notary service...\\n'
  printf 'Submission ID received\\n  id: 2efe2717-52ef-43a5-96dc-0797e4ca1041\\n'
  printf 'Waiting for processing to complete.\\nProcessing complete\\n'
  printf '  id: 2efe2717-52ef-43a5-96dc-0797e4ca1041\\n  status: %s\\n' ${sh(status)}
  exit ${submitExit}
fi
if [ "$1" = "notarytool" ] && [ "$2" = "log" ]; then
  printf '{"status": "Invalid", "issues": [{"message": "The signature of the binary is invalid."}]}\\n'
  exit 0
fi
exit 0
`;
}

const dittoShim = `out=
for a in "$@"; do out=$a; done
: > "$out"
exit 0
`;

function notarizeEnv(dir: string, tools: Shims, extra: Record<string, string | undefined> = {}) {
  const rt = join(dir, "rt");
  mkdirSync(rt, { recursive: true });
  return {
    ...noSigningSecrets,
    ...tools.env,
    ...notarySecrets,
    PARLA_SIGNING_MODE: "developer-id",
    RUNNER_TEMP: rt,
    ...extra,
  };
}

function expectNoNotarySecrets(text: string) {
  expect(text).not.toContain(notaryKeyBody);
  expect(text).not.toContain(notarySecrets.NOTARY_KEY_ID);
  expect(text).not.toContain(notarySecrets.NOTARY_ISSUER);
}

// Apple's Developer ID G2 intermediate, pinned in release:keychain.
const g2caUrl = "https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer";
const g2caSha256 = "f16cd3c54c7f83cea4bf1a3e6a0819c8aaa8e4a1528fd144715f350643d2df3a";

/** curl writes a placeholder certificate to its -o path. */
const curlShim = `out=
prev=
for a in "$@"; do
  [ "$prev" = "-o" ] && out=$a
  prev=$a
done
printf 'fake intermediate\\n' > "$out"
exit 0
`;

/** shasum reports `hash` for any file, in shasum's own format. */
function shasumShim(hash = g2caSha256) {
  return `for a in "$@"; do last=$a; done
printf '%s  %s\\n' ${sh(hash)} "$last"
exit 0
`;
}

/** The download tools release:keychain uses for the intermediate. */
function intermediateTools(hash?: string) {
  return { curl: curlShim, shasum: shasumShim(hash) };
}

describe("developer-id signing mode", () => {
  test("selects developer-id over self-signed and writes the job summary", () => {
    const dir = makeTemp("parla-signing-mode-");
    const summary = join(dir, "summary.md");
    writeFileSync(summary, "");
    const out = run(["mise-tasks/release/signing-mode"], {
      env: {
        ...noSigningSecrets,
        ...selfSignedSecrets,
        ...developerIdSecrets(),
        GITHUB_STEP_SUMMARY: summary,
      },
    });
    expect(out.code, out.stderr).toBe(0);
    expect(out.stdout).toBe("developer-id\n");
    expect(readFileSync(summary, "utf8")).toBe("Signing mode: developer-id\n");
  });

  test("fails on an incomplete Developer ID configuration naming the missing variable", () => {
    const secrets = developerIdSecrets();
    const p12Only = run(["mise-tasks/release/signing-mode"], {
      env: { ...noSigningSecrets, ...notarySecrets, MACOS_DEVELOPER_ID_P12: secrets.MACOS_DEVELOPER_ID_P12 },
    });
    expect(p12Only.code).not.toBe(0);
    expect(p12Only.stderr).toContain("MACOS_DEVELOPER_ID_PASSWORD");
    expect(p12Only.stdout).not.toContain("developer-id");
    expect(p12Only.stdout + p12Only.stderr).not.toContain(secrets.MACOS_DEVELOPER_ID_P12);

    const passwordOnly = run(["mise-tasks/release/signing-mode"], {
      env: {
        ...noSigningSecrets,
        ...selfSignedSecrets,
        MACOS_DEVELOPER_ID_PASSWORD: secrets.MACOS_DEVELOPER_ID_PASSWORD,
      },
    });
    expect(passwordOnly.code).not.toBe(0);
    expect(passwordOnly.stderr).toContain("MACOS_DEVELOPER_ID_P12");
    expect(passwordOnly.stdout + passwordOnly.stderr).not.toContain(secrets.MACOS_DEVELOPER_ID_PASSWORD);
  });

  test("Developer ID without the notary key fails naming the missing variables", () => {
    const secrets = developerIdSecrets();
    const out = run(["mise-tasks/release/signing-mode"], {
      env: {
        ...noSigningSecrets,
        MACOS_DEVELOPER_ID_P12: secrets.MACOS_DEVELOPER_ID_P12,
        MACOS_DEVELOPER_ID_PASSWORD: secrets.MACOS_DEVELOPER_ID_PASSWORD,
        NOTARY_KEY_ID: notarySecrets.NOTARY_KEY_ID,
      },
    });
    expect(out.code).not.toBe(0);
    expect(out.stderr).toContain("NOTARY_KEY_P8");
    expect(out.stderr).toContain("NOTARY_ISSUER");
    expect(out.stderr).not.toContain("NOTARY_KEY_ID");
    expectNoNotarySecrets(out.stdout + out.stderr);
  });

  test("never prints Developer ID or notary secret values", () => {
    const secrets = developerIdSecrets();
    const out = run(["mise-tasks/release/signing-mode"], {
      env: { ...noSigningSecrets, ...secrets },
    });
    expect(out.code, out.stderr).toBe(0);
    const combined = out.stdout + out.stderr;
    expect(combined).not.toContain(secrets.MACOS_DEVELOPER_ID_P12);
    expect(combined).not.toContain(secrets.MACOS_DEVELOPER_ID_PASSWORD);
    expectNoNotarySecrets(combined);
  });
});

describe("developer-id keychain", () => {
  test("imports the Developer ID p12 and writes the identity name and team id", () => {
    const secrets = developerIdSecrets();
    const dir = makeTemp("parla-sign-");
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const tools = fakeTools(dir, {
      security: securityShim({ keychains: ["/Users/test/Library/Keychains/login.keychain-db"] }),
      ...intermediateTools(),
    });
    const out = run(["mise-tasks/release/keychain"], {
      env: { ...noSigningSecrets, ...tools.env, ...secrets, PARLA_SIGNING_MODE: "developer-id", RUNNER_TEMP: rt },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    const keychain = `${rt}/parla-signing.keychain-db`;
    // The intermediate is downloaded, checked against the pin, then imported.
    const cer = `${rt}/DeveloperIDG2CA.cer`;
    const curl = calls.findIndex((l) => l.startsWith("curl ") && l.includes(g2caUrl) && l.includes(`-o ${cer}`));
    const shasum = calls.indexOf(`shasum -a 256 ${cer}`);
    const create = calls.findIndex((l) => l.startsWith("security create-keychain "));
    const importCa = calls.indexOf(`security import ${cer} -k ${keychain}`);
    expect(curl, calls.join("\n")).toBeGreaterThanOrEqual(0);
    expect(shasum).toBeGreaterThan(curl);
    expect(create).toBeGreaterThan(shasum);
    expect(importCa).toBeGreaterThan(create);
    expect(existsSync(cer)).toBe(false);
    const imported = calls.find((l) => l.startsWith("security import ") && l.includes("cert.p12"));
    expect(imported).toContain(`${rt}/cert.p12 -k ${keychain}`);
    expect(imported).toContain(`-P ${secrets.MACOS_DEVELOPER_ID_PASSWORD}`);
    expect(imported).toContain("-T /usr/bin/codesign");
    expect(calls).toContain("import-p12: present");
    expect(calls).toContain("partition-list-p12: missing");
    expect(calls).toContain(
      `security list-keychains -d user -s ${keychain} /Users/test/Library/Keychains/login.keychain-db`,
    );
    expect(readFileSync(join(rt, "parla-signing-identity"), "utf8")).toBe(`${developerIdName}\n`);
    expect(readFileSync(join(rt, "parla-signing-team-id"), "utf8")).toBe(`${teamId}\n`);
    expect(existsSync(join(rt, "cert.p12"))).toBe(false);
    const combined = out.stdout + out.stderr;
    expect(combined).not.toContain(secrets.MACOS_DEVELOPER_ID_P12);
    expect(combined).not.toContain(secrets.MACOS_DEVELOPER_ID_PASSWORD);
  });

  test("rejects a certificate that is not a Developer ID Application", () => {
    const cert = selfSignedCert();
    const dir = makeTemp("parla-sign-");
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const tools = fakeTools(dir, { security: securityShim(), ...intermediateTools() });
    const out = run(["mise-tasks/release/keychain"], {
      env: {
        ...noSigningSecrets,
        ...tools.env,
        PARLA_SIGNING_MODE: "developer-id",
        RUNNER_TEMP: rt,
        MACOS_DEVELOPER_ID_P12: cert.p12,
        MACOS_DEVELOPER_ID_PASSWORD: cert.password,
      },
    });
    expect(out.code).not.toBe(0);
    expect(out.stderr).toContain("Developer ID Application");
    expect(existsSync(join(rt, "cert.p12"))).toBe(false);
    expect(existsSync(join(rt, "parla-signing-identity"))).toBe(false);
    expect(out.stdout + out.stderr).not.toContain(cert.password);
  });
});

describe("developer-id intermediate certificate", () => {
  test("a hash mismatch fails before any keychain is made and leaves nothing behind", () => {
    const secrets = developerIdSecrets();
    const dir = makeTemp("parla-sign-");
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const tools = fakeTools(dir, {
      security: securityShim(),
      ...intermediateTools("0".repeat(64)),
    });
    const out = run(["mise-tasks/release/keychain"], {
      env: { ...noSigningSecrets, ...tools.env, ...secrets, PARLA_SIGNING_MODE: "developer-id", RUNNER_TEMP: rt },
    });
    expect(out.code).not.toBe(0);
    expect(out.stderr).toContain("SHA-256");
    expect(out.stderr).toContain(g2caUrl);
    const calls = tools.calls();
    expect(calls.some((l) => l.startsWith("security "))).toBe(false);
    for (const f of ["DeveloperIDG2CA.cer", "cert.p12", "cert.pem", "parla-signing-identity", "parla-signing-team-id"]) {
      expect(existsSync(join(rt, f)), f).toBe(false);
    }
    expect(out.stdout + out.stderr).not.toContain(secrets.MACOS_DEVELOPER_ID_PASSWORD);
  });

  test("a failed download fails the job", () => {
    const secrets = developerIdSecrets();
    const dir = makeTemp("parla-sign-");
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const tools = fakeTools(dir, { security: securityShim(), curl: "exit 22\n", shasum: shasumShim() });
    const out = run(["mise-tasks/release/keychain"], {
      env: { ...noSigningSecrets, ...tools.env, ...secrets, PARLA_SIGNING_MODE: "developer-id", RUNNER_TEMP: rt },
    });
    expect(out.code).not.toBe(0);
    expect(tools.calls().some((l) => l.startsWith("security "))).toBe(false);
  });

  test("self-signed mode downloads nothing", () => {
    const cert = selfSignedCert();
    const dir = makeTemp("parla-sign-");
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const tools = fakeTools(dir, { security: securityShim(), ...intermediateTools() });
    const out = run(["mise-tasks/release/keychain"], {
      env: {
        ...noSigningSecrets,
        ...tools.env,
        PARLA_SIGNING_MODE: "self-signed",
        RUNNER_TEMP: rt,
        MACOS_SELF_SIGNED_P12: cert.p12,
        MACOS_SELF_SIGNED_PASSWORD: cert.password,
      },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls.some((l) => l.startsWith("curl ") || l.startsWith("shasum "))).toBe(false);
    expect(calls.filter((l) => l.startsWith("security import "))).toHaveLength(1);
  });

  test("adhoc mode downloads nothing", () => {
    const dir = makeTemp("parla-sign-");
    const tools = fakeTools(dir, intermediateTools());
    const out = run(["mise-tasks/release/keychain"], {
      env: { ...noSigningSecrets, ...tools.env, PARLA_SIGNING_MODE: "adhoc", RUNNER_TEMP: undefined },
    });
    expect(out.code).toBe(0);
    expect(tools.calls()).toEqual([]);
  });

  test("the pinned hash and source are recorded in the task and CONTRIBUTING.md", () => {
    for (const f of ["mise-tasks/release/keychain", "CONTRIBUTING.md"]) {
      const text = readFileSync(join(root, f), "utf8");
      expect(text, f).toContain(g2caUrl);
      expect(text, f).toContain(g2caSha256);
    }
  });
});

describe("developer-id sign and dmg", () => {
  test("sign uses the Developer ID name with hardened runtime, timestamp and entitlements", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir, true);
    const identity = join(dir, "identity");
    writeFileSync(identity, `${developerIdName}\n`);
    const tools = fakeTools(dir, { codesign: codesignShim({ entitlements }), file: fileShim });
    const out = run(["mise-tasks/release/sign", "--", app, "--identity-file", identity], {
      env: { ...noSigningSecrets, ...tools.env },
    });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls().filter((l) => l.startsWith("codesign "));
    expect(calls).toHaveLength(3);
    for (const call of calls) {
      expect(call).toContain("--options runtime --timestamp");
      expect(call).toContain(`--entitlements ${entitlements}`);
      expect(call).toContain(`--sign ${developerIdName} `);
    }
    expect(calls[0]).toContain("Helper.app/Contents/MacOS/Helper");
    expect(calls.at(-1)).toEndWith(` ${app}`);
  });

  test("dmg signs the image with the Developer ID name and a timestamp", () => {
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    const identity = join(dir, "identity");
    writeFileSync(identity, `${developerIdName}\n`);
    const tools = fakeTools(dir, dmgTools({ codesign: codesignShim({ entitlements }) }));
    const out = run(["mise-tasks/release/dmg", "--", app, "1.2.3", "--identity-file", identity], {
      env: { ...noSigningSecrets, ...tools.env, PARLA_RELEASE_ASSETS: join(dir, "assets") },
    });
    expect(out.code, out.stderr).toBe(0);
    const codesign = tools.calls().filter((l) => l.startsWith("codesign "));
    expect(codesign).toHaveLength(1);
    expect(codesign[0]).toContain(`--timestamp --sign ${developerIdName} `);
  });
});

describe("release notarize task", () => {
  test("notarizes the app as a zip, then staples the app", () => {
    const dir = makeTemp("parla-notarize-");
    const app = makeApp(dir);
    const tools = fakeTools(dir, { xcrun: xcrunShim(dir, "Accepted"), ditto: dittoShim });
    const out = run(["sh", "mise-tasks/release/notarize", "--", app], { env: notarizeEnv(dir, tools) });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    const ditto = calls.find((l) => l.startsWith("ditto "));
    expect(ditto).toMatch(new RegExp(`^ditto -c -k --keepParent ${re(app)} \\S+\\.zip$`));
    const zip = ditto!.split(" ").at(-1)!;
    const submit = calls.findIndex((l) => l.startsWith("xcrun notarytool submit "));
    expect(calls[submit]).toBe(
      `xcrun notarytool submit ${zip} --key ${calls.find((l) => l.startsWith("key-path: "))!.slice(10)}` +
        ` --key-id ${notarySecrets.NOTARY_KEY_ID} --issuer ${notarySecrets.NOTARY_ISSUER} --wait --timeout 30m`,
    );
    expect(calls).toContain("key-content: match");
    expect(calls).toContain("key-mode: -rw-------");
    const staple = calls.indexOf(`xcrun stapler staple ${app}`);
    const validate = calls.indexOf(`xcrun stapler validate ${app}`);
    expect(staple).toBeGreaterThan(submit);
    expect(validate).toBeGreaterThan(staple);
    // The key file and the zip are gone afterwards.
    expect(existsSync(calls.find((l) => l.startsWith("key-path: "))!.slice(10))).toBe(false);
    expect(existsSync(zip)).toBe(false);
    expectNoNotarySecrets(out.stdout + out.stderr);
  });

  test("notarizes and staples the dmg directly", () => {
    const dir = makeTemp("parla-notarize-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg");
    const tools = fakeTools(dir, { xcrun: xcrunShim(dir, "Accepted"), ditto: dittoShim });
    const out = run(["sh", "mise-tasks/release/notarize", "--", dmg], { env: notarizeEnv(dir, tools) });
    expect(out.code, out.stderr).toBe(0);
    const calls = tools.calls();
    expect(calls.some((l) => l.startsWith("ditto "))).toBe(false);
    const submit = calls.findIndex((l) => l.startsWith(`xcrun notarytool submit ${dmg} --key `));
    expect(submit).toBeGreaterThanOrEqual(0);
    expect(calls.indexOf(`xcrun stapler staple ${dmg}`)).toBeGreaterThan(submit);
    expect(calls).toContain(`xcrun stapler validate ${dmg}`);
    expectNoNotarySecrets(out.stdout + out.stderr);
  });

  test("an Invalid submission fails with the notary log and no staple", () => {
    const dir = makeTemp("parla-notarize-");
    const dmg = join(dir, "Parla-1.2.3-macos-universal.dmg");
    writeFileSync(dmg, "dmg");
    const tools = fakeTools(dir, { xcrun: xcrunShim(dir, "Invalid", 1), ditto: dittoShim });
    const out = run(["sh", "mise-tasks/release/notarize", "--", dmg], { env: notarizeEnv(dir, tools) });
    expect(out.code).not.toBe(0);
    const calls = tools.calls();
    expect(
      calls.some((l) =>
        l.startsWith("xcrun notarytool log 2efe2717-52ef-43a5-96dc-0797e4ca1041 --key ") &&
        l.includes(`--key-id ${notarySecrets.NOTARY_KEY_ID} --issuer ${notarySecrets.NOTARY_ISSUER}`),
      ),
    ).toBe(true);
    expect(out.stdout + out.stderr).toContain("The signature of the binary is invalid.");
    expect(out.stderr).toContain("Invalid");
    expect(calls.some((l) => l.startsWith("xcrun stapler "))).toBe(false);
    expect(existsSync(calls.find((l) => l.startsWith("key-path: "))!.slice(10))).toBe(false);
    expectNoNotarySecrets(out.stdout + out.stderr);
  });

  test("does nothing outside developer-id mode", () => {
    for (const mode of ["adhoc", "self-signed"]) {
      const dir = makeTemp("parla-notarize-");
      const dmg = join(dir, "Parla.dmg");
      writeFileSync(dmg, "dmg");
      const tools = fakeTools(dir, { xcrun: xcrunShim(dir, "Accepted"), ditto: dittoShim });
      const out = run(["sh", "mise-tasks/release/notarize", "--", dmg], {
        env: { ...noSigningSecrets, ...tools.env, PARLA_SIGNING_MODE: mode },
      });
      expect(out.code, out.stderr).toBe(0);
      expect(tools.calls()).toEqual([]);
    }
  });

  test("requires the notary key variables in developer-id mode", () => {
    const dir = makeTemp("parla-notarize-");
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const tools = fakeTools(dir, { xcrun: xcrunShim(dir, "Accepted"), ditto: dittoShim });
    const out = run(["sh", "mise-tasks/release/notarize", "--", dmg], {
      env: notarizeEnv(dir, tools, { NOTARY_ISSUER: undefined }),
    });
    expect(out.code).not.toBe(0);
    expect(out.stderr).toContain("NOTARY_ISSUER");
    expect(tools.calls()).toEqual([]);
    expectNoNotarySecrets(out.stdout + out.stderr);
  });

  test("is a mise file task", () => {
    const toml = readFileSync(join(root, "mise.toml"), "utf8");
    expect(toml).not.toContain('[tasks."release:notarize"]');
    expect(readFileSync(join(root, "mise-tasks/release/notarize"), "utf8")).toContain("#MISE description=");
  });
});

describe("developer-id verify", () => {
  function devIdVerifyTools(
    dir: string,
    opts: { dmgSource?: string; appSource?: string; team?: string } = {},
  ) {
    const team = opts.team ?? teamId;
    return fakeTools(dir, {
      codesign: codesignShim({
        entitlements,
        flags: [
          "Identifier=com.justparla.parla",
          "CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+0 location=embedded",
          `Authority=Developer ID Application: Example Maintainer (${team})`,
          `TeamIdentifier=${team}`,
        ].join("\n"),
      }),
      otool: otoolShim(["/usr/lib/libSystem.B.dylib"]),
      spctl: `if [ "$3" = "-t" ]; then src=${sh(opts.dmgSource ?? "Notarized Developer ID")}; else src=${sh(opts.appSource ?? "Notarized Developer ID")}; fi
for a in "$@"; do last=$a; done
printf '%s: accepted\\nsource=%s\\norigin=%s\\n' "$last" "$src" ${sh(developerIdName)} >&2
exit 0
`,
    });
  }

  test("checks Gatekeeper on the dmg and the app and the team identifier", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const tools = devIdVerifyTools(dir);
    const out = run(["mise-tasks/release/verify", "--", app, dmg, "--developer-id", teamId], {
      env: tools.env,
    });
    expect(out.code, out.stdout + out.stderr).toBe(0);
    expect(out.stdout).toContain("verify: ok");
    const calls = tools.calls();
    expect(calls).toContain(`spctl -a -vvv -t install ${dmg}`);
    expect(calls).toContain(`spctl -a -vv ${app}`);
    expect(calls).toContain(`codesign -dv ${app}`);
    expect(calls).toContain(`otool -L ${app}/Contents/MacOS/Parla`);
    expect(calls.some((l) => l.includes("-d -r-"))).toBe(false);
  });

  test("rejects a dmg that is signed but not notarized", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const tools = devIdVerifyTools(dir, { dmgSource: "Developer ID" });
    const out = run(["mise-tasks/release/verify", "--", app, dmg, "--developer-id", teamId], {
      env: tools.env,
    });
    expect(out.code).not.toBe(0);
    expect(out.stderr).toContain("Notarized Developer ID");
    expect(out.stderr).toContain(dmg);
  });

  test("rejects an app that is not notarized", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const tools = devIdVerifyTools(dir, { appSource: "Unnotarized Developer ID" });
    const out = run(["mise-tasks/release/verify", "--", app, dmg, "--developer-id", teamId], {
      env: tools.env,
    });
    expect(out.code).not.toBe(0);
    expect(out.stderr).toContain(app);
  });

  test("rejects another team identifier", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    const tools = devIdVerifyTools(dir, { team: "ZZZZZ99999" });
    const out = run(["mise-tasks/release/verify", "--", app, dmg, "--developer-id", teamId], {
      env: tools.env,
    });
    expect(out.code).not.toBe(0);
    expect(out.stderr).toContain(`TeamIdentifier=${teamId}`);
  });

  test("requires exactly one mode and a well-formed team id", () => {
    const dir = makeTemp("parla-verify-");
    const app = makeApp(dir);
    addCallHelper(app);
    const dmg = join(dir, "Parla.dmg");
    writeFileSync(dmg, "dmg");
    for (const args of [
      [app, dmg, "--adhoc", "--developer-id", teamId],
      [app, dmg, "--self-signed", "0123456789ABCDEF0123456789ABCDEF01234567", "--developer-id", teamId],
      [app, dmg, "--developer-id", "not a team"],
      [app, dmg, "--developer-id"],
    ]) {
      const out = run(["mise-tasks/release/verify", "--", ...args]);
      expect(out.code, args.join(" ")).toBe(2);
      expect(out.stdout + out.stderr).toContain("usage:");
    }
  });
});

describe("developer-id tasks never print signing secrets", () => {
  test("keychain, sign, notarize, dmg, verify and cleanup keep secrets off stdout and stderr", () => {
    const secrets = developerIdSecrets();
    const dir = makeTemp("parla-sign-");
    const app = makeApp(dir);
    addCallHelper(app);
    const rt = join(dir, "rt");
    mkdirSync(rt, { recursive: true });
    const tools = fakeTools(dir, {
      codesign: codesignShim({
        entitlements,
        flags: `CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+0 location=embedded\nTeamIdentifier=${teamId}`,
      }),
      security: securityShim(),
      file: fileShim,
      ...dmgTools(),
      otool: otoolShim(["/usr/lib/libSystem.B.dylib"]),
      xcrun: xcrunShim(dir, "Accepted"),
      ditto: dittoShim,
      ...intermediateTools(),
      spctl: `printf 'accepted\\nsource=Notarized Developer ID\\n' >&2\nexit 0\n`,
    });
    const identity = join(rt, "parla-signing-identity");
    const env = {
      ...noSigningSecrets,
      ...tools.env,
      ...secrets,
      PARLA_SIGNING_MODE: "developer-id",
      RUNNER_TEMP: rt,
      PARLA_RELEASE_ASSETS: join(dir, "assets"),
    };
    const dmg = join(dir, "assets", "Parla-0.0.0-macos-universal.dmg");
    const tasks: string[][] = [
      ["mise-tasks/release/signing-mode"],
      ["mise-tasks/release/keychain"],
      ["mise-tasks/release/sign", "--", app, "--identity-file", identity],
      ["sh", "mise-tasks/release/notarize", "--", app],
      ["mise-tasks/release/dmg", "--", app, "0.0.0", "--identity-file", identity],
      ["sh", "mise-tasks/release/notarize", "--", dmg],
      ["mise-tasks/release/verify", "--", app, dmg, "--developer-id", teamId],
      ["mise-tasks/release/cleanup"],
    ];
    for (const args of tasks) {
      const out = run(args, { env });
      expect(out.code, `${args.join(" ")}: ${out.stderr}`).toBe(0);
      const combined = out.stdout + out.stderr;
      expect(combined, `${args.join(" ")} leaked the p12`).not.toContain(secrets.MACOS_DEVELOPER_ID_P12);
      expect(combined, `${args.join(" ")} leaked the password`).not.toContain(
        secrets.MACOS_DEVELOPER_ID_PASSWORD,
      );
      expectNoNotarySecrets(combined);
    }
    expect(existsSync(join(rt, "parla-signing-identity"))).toBe(false);
    expect(existsSync(join(rt, "parla-signing-team-id"))).toBe(false);
  });
});

describe("release workflow macos-package job", () => {
  const workflow = readFileSync(join(root, ".github/workflows/release-build.yml"), "utf8");
  const sign = workflow.slice(workflow.indexOf("\n  macos-package:\n"), workflow.indexOf("\n  publish:\n"));

  function stepIndex(name: string) {
    const i = sign.indexOf(`- name: ${name}\n`);
    expect(i, name).toBeGreaterThanOrEqual(0);
    return i;
  }

  function step(name: string) {
    const start = stepIndex(name);
    const next = sign.indexOf("\n      - name: ", start + 1);
    return sign.slice(start, next < 0 ? undefined : next);
  }

  test("notarizes the app before the dmg and the dmg before the update signature", () => {
    const order = [
      stepIndex("Sign app"),
      stepIndex("Notarize app"),
      stepIndex("Create dmg"),
      stepIndex("Notarize dmg"),
      stepIndex("Sign update"),
      stepIndex("Verify"),
    ];
    expect([...order].sort((a, b) => a - b)).toEqual(order);
  });

  test("passes the Developer ID and notary secrets only where they are used", () => {
    for (const name of ["Signing mode", "Create signing keychain"]) {
      expect(step(name)).toContain("MACOS_DEVELOPER_ID_P12: ${{ secrets.MACOS_DEVELOPER_ID_P12 }}");
      expect(step(name)).toContain("MACOS_DEVELOPER_ID_PASSWORD: ${{ secrets.MACOS_DEVELOPER_ID_PASSWORD }}");
    }
    for (const name of ["Signing mode", "Notarize app", "Notarize dmg"]) {
      for (const key of ["NOTARY_KEY_P8", "NOTARY_KEY_ID", "NOTARY_ISSUER"]) {
        expect(step(name)).toContain(`${key}: \${{ secrets.${key} }}`);
      }
    }
    for (const name of ["Sign app", "Create dmg", "Sign update", "Verify"]) {
      expect(step(name)).not.toContain("NOTARY_");
      expect(step(name)).not.toContain("MACOS_DEVELOPER_ID");
    }
    expect(step("Signing arguments")).toContain("developer-id)");
    expect(step("Notarize app")).toContain("mise run release:notarize -- target/release-assets/Parla.app");
  });
});
