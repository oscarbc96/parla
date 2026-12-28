/**
 * The README pictures: the real Parla window on the demo workspace
 * (`PARLA_FIXTURE=demo`, never a real account).
 *
 *   bun scripts/readme-shots.ts            capture assets/screenshots/*.webp (macOS, a GUI session)
 *   bun scripts/readme-shots.ts --check    fail when the README or the images are stale
 *
 * `manifest.json` records a hash of the files that decide what the pictures
 * show (the demo workspace and the built-in theme), so `--check`
 * (`mise run readme:check-shots`, part of the hooks) fails when they change.
 * A layout change elsewhere is not detected: run `readme:shots` after one.
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { has, inRepo } from "./lib";
import { MAX_BYTES } from "./site-shots";

export interface Shot {
  file: string;
  view: "conversation" | "thread" | "switcher" | "search" | "call";
  appearance: "light" | "dark";
}

export const SHOTS: Shot[] = [
  { file: "thread-light.webp", view: "thread", appearance: "light" },
  { file: "thread-dark.webp", view: "thread", appearance: "dark" },
  { file: "search.webp", view: "search", appearance: "light" },
  { file: "call.webp", view: "call", appearance: "dark" },
];

export const INPUTS = [
  "crates/core/domain/src/test_support/demo.rs",
  "apps/desktop/src/demo.rs",
  "apps/desktop/src/demo/shared-screen.png",
  "assets/themes/parla.json",
];

export interface Manifest {
  inputs: string;
  shots: Record<string, { bytes: number }>;
}

const DIR = "assets/screenshots";
const WIDTH = 1640;
const FIX = "run `mise run readme:shots` on a Mac and commit assets/screenshots";

export function shotArgs(shot: Shot, out: string, build: boolean): string[] {
  return [
    "--env", "PARLA_FIXTURE=demo",
    "--env", `PARLA_DEMO_VIEW=${shot.view}`,
    "--appearance", shot.appearance,
    "--wait-log", "demo view shown",
    "--delay", "3000",
    "--timeout", "120000",
    "--out", out,
    ...(build ? [] : ["--no-build"]),
  ];
}

/** File names under assets/screenshots that the README shows. */
export function readmeImages(readme: string): string[] {
  return [...readme.matchAll(/(?:src|srcset)="assets\/screenshots\/([^"]+)"/g)].map((m) => m[1]!);
}

/** One hash over every input, or null when one is missing. */
export function inputsHash(inputs: string[], hashOf: (path: string) => string | null): string | null {
  const hashes = inputs.map(hashOf);
  if (hashes.includes(null)) return null;
  return new Bun.CryptoHasher("sha256").update(hashes.join("\n")).digest("hex");
}

export function check(o: {
  manifest: Manifest;
  readme: string;
  inputs: string[];
  hashOf: (path: string) => string | null;
  size: (file: string) => number | null;
}): string[] {
  const errors: string[] = [];
  const missing = o.inputs.filter((p) => o.hashOf(p) === null);
  for (const p of missing) errors.push(`input ${p} is missing; fix INPUTS in scripts/readme-shots.ts`);
  if (missing.length === 0 && inputsHash(o.inputs, o.hashOf) !== o.manifest.inputs) {
    errors.push(`the demo workspace or theme changed since the README pictures were taken; ${FIX}`);
  }
  const made = SHOTS.map((s) => s.file);
  const shown = readmeImages(o.readme);
  for (const f of shown) {
    if (!made.includes(f)) errors.push(`${f}: in README.md but not made by readme:shots`);
  }
  for (const f of made) {
    if (!shown.includes(f)) errors.push(`${f}: made by readme:shots but not shown in README.md`);
    if (!o.manifest.shots[f]) errors.push(`${f}: not in the manifest; ${FIX}`);
    const bytes = o.size(f);
    if (bytes === null) errors.push(`${f}: image missing; ${FIX}`);
    else if (bytes > MAX_BYTES) errors.push(`${f}: ${bytes} bytes, over ${MAX_BYTES}`);
  }
  return errors;
}

const hashFile = (path: string) =>
  existsSync(inRepo(path))
    ? new Bun.CryptoHasher("sha256").update(readFileSync(inRepo(path))).digest("hex")
    : null;

const manifestPath = () => inRepo(DIR, "manifest.json");

function runCheck(): number {
  const manifest: Manifest = existsSync(manifestPath())
    ? JSON.parse(readFileSync(manifestPath(), "utf8"))
    : { inputs: "", shots: {} };
  const errors = check({
    manifest,
    readme: readFileSync(inRepo("README.md"), "utf8"),
    inputs: INPUTS,
    hashOf: hashFile,
    size: (f) => (existsSync(inRepo(DIR, f)) ? statSync(inRepo(DIR, f)).size : null),
  });
  for (const e of errors) console.error(`readme-shots: ${e}`);
  if (errors.length === 0) console.log("readme-shots: ok");
  return errors.length ? 1 : 0;
}

async function render(): Promise<number> {
  const sharp: typeof import("sharp") = createRequire(inRepo("site/package.json"))("sharp");
  const tmp = inRepo("target/shots/readme");
  mkdirSync(tmp, { recursive: true });
  mkdirSync(inRepo(DIR), { recursive: true });
  const manifest: Manifest = { inputs: inputsHash(INPUTS, hashFile)!, shots: {} };
  for (const [i, shot] of SHOTS.entries()) {
    const png = join(tmp, shot.file.replace(".webp", ".png"));
    const r = spawnSync("bun", [inRepo("scripts/app-shot.ts"), ...shotArgs(shot, png, i === 0)], {
      stdio: "inherit",
    });
    if (r.status !== 0) return 1;
    const img = sharp(png).resize({ width: WIDTH, withoutEnlargement: true });
    let buf: Buffer = Buffer.alloc(0);
    for (let q = 90; q >= 40; q -= 5) {
      buf = await img.clone().webp({ quality: q, effort: 6 }).toBuffer();
      if (buf.length <= MAX_BYTES) break;
    }
    if (buf.length > MAX_BYTES) {
      console.error(`readme-shots: ${shot.file} is ${buf.length} bytes, over ${MAX_BYTES}`);
      return 1;
    }
    writeFileSync(inRepo(DIR, shot.file), buf);
    manifest.shots[shot.file] = { bytes: buf.length };
    console.log(`readme-shots: ${shot.file} ${(buf.length / 1024).toFixed(0)} KB`);
  }
  writeFileSync(manifestPath(), `${JSON.stringify(manifest, null, 2)}\n`);
  return 0;
}

if (import.meta.main) {
  const argv = process.argv.slice(2);
  process.exit(has(argv, "--check") ? runCheck() : await render());
}
