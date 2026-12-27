/**
 * Two checkouts at different paths share one CARGO_TARGET_DIR. The vendored
 * gpui-fast build script publishes its own folder as `DEP_GPUI_ROOT`, so it
 * must run again for the second checkout. A throwaway workspace holds the real
 * build.rs and `.cargo/config.toml`, and a consumer that reads the folder as
 * gpui-fast-apple does.
 */
import { afterAll, describe, expect, test } from "bun:test";
import { cpSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const root = join(import.meta.dir, "..");
const dir = mkdtempSync(join(tmpdir(), "gpui-root-"));
afterAll(() => rmSync(dir, { recursive: true, force: true }));

const CONSUMER_BUILD = `
fn main() {
    println!("cargo::rerun-if-env-changed=DEP_GPUI_ROOT");
    let root = std::path::PathBuf::from(std::env::var_os("DEP_GPUI_ROOT").unwrap());
    let scene = root.join("src/scene.rs");
    println!("cargo::rerun-if-changed={}", scene.display());
    std::fs::read_to_string(&scene).expect("scene.rs of the published folder");
    println!("cargo::rustc-env=GPUI_ROOT={}", root.display());
}
`;

function checkout(name: string): string {
  const at = join(dir, name);
  const write = (path: string, body: string) => {
    mkdirSync(dirname(join(at, path)), { recursive: true });
    writeFileSync(join(at, path), body);
  };
  const pkg = (pkgName: string, extra = "") => `[package]\nname = "${pkgName}"\nversion = "0.1.0"\nedition = "2021"\n${extra}`;
  write("Cargo.toml", '[workspace]\nmembers = ["app", "third_party/gpui/gpui-fast"]\nresolver = "2"\n');
  write("third_party/gpui/gpui-fast/Cargo.toml", pkg("gpui-fast", 'links = "gpui"\n[features]\nleak-detection = []\nhot-reload = []\n'));
  write("third_party/gpui/gpui-fast/src/lib.rs", "");
  write("third_party/gpui/gpui-fast/src/scene.rs", "");
  write("app/Cargo.toml", pkg("app", '[dependencies]\ngpui-fast = { path = "../third_party/gpui/gpui-fast" }\n'));
  write("app/build.rs", CONSUMER_BUILD);
  write("app/src/main.rs", 'fn main() { print!("{}", env!("GPUI_ROOT")); }\n');
  cpSync(join(root, "third_party/gpui/gpui-fast/build.rs"), join(at, "third_party/gpui/gpui-fast/build.rs"));
  if (existsSync(join(root, ".cargo/config.toml"))) {
    mkdirSync(join(at, ".cargo"), { recursive: true });
    cpSync(join(root, ".cargo/config.toml"), join(at, ".cargo/config.toml"));
  }
  return at;
}

/** Builds and runs the consumer; returns the gpui folder it was built from. */
function gpuiRootOf(at: string): string {
  const env = { ...process.env, CARGO_TARGET_DIR: join(dir, "target") };
  const p = Bun.spawnSync(["cargo", "run", "--quiet", "--offline", "-p", "app"], { cwd: at, env });
  if (p.exitCode !== 0) throw new Error(p.stderr.toString());
  return p.stdout.toString();
}

describe.skipIf(process.platform === "win32")("gpui-fast build script with a shared target folder", () => {
  // Both exist before the first build, so no file of the second is newer than it.
  const first = checkout("first");
  const second = checkout("second");
  const third = checkout("third");
  const folder = "third_party/gpui/gpui-fast";

  test("publishes the folder of the checkout being built", () => {
    expect(gpuiRootOf(first)).toEndWith(join("first", folder));
    expect(gpuiRootOf(second)).toEndWith(join("second", folder));
  }, 300_000);

  test("builds after the earlier checkout is removed", () => {
    rmSync(first, { recursive: true, force: true });
    rmSync(second, { recursive: true, force: true });
    expect(gpuiRootOf(third)).toEndWith(join("third", folder));
  }, 300_000);
});
