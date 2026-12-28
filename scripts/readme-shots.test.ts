import { describe, expect, test } from "bun:test";
import { check, inputsHash, readmeImages, shotArgs, SHOTS, type Manifest } from "./readme-shots";

const hashes = new Map([["a", "1"], ["b", "2"]]);
const hashOf = (p: string) => hashes.get(p) ?? null;
const files = SHOTS.map((s) => s.file);
const manifest: Manifest = {
  inputs: inputsHash(["a", "b"], hashOf)!,
  shots: Object.fromEntries(files.map((f) => [f, { bytes: 10 }])),
};
const readme = files.map((f) => `<img src="assets/screenshots/${f}">`).join("\n");
const run = (over: Partial<Parameters<typeof check>[0]> = {}) =>
  check({ manifest, readme, inputs: ["a", "b"], hashOf, size: () => 10, ...over }).join("\n");

describe("shots", () => {
  test("every shot is taken on the demo workspace, never a real account", () => {
    for (const s of SHOTS) {
      const args = shotArgs(s, "out.png", true);
      expect(args.join(" ")).toContain("--env PARLA_FIXTURE=demo");
      expect(args).toContain(`PARLA_DEMO_VIEW=${s.view}`);
      expect(args).toContain("--appearance");
    }
  });
  test("the hero has a light and a dark image of the same view", () => {
    const hero = SHOTS.filter((s) => s.file.startsWith("thread-"));
    expect(hero.map((s) => [s.view, s.appearance])).toEqual([
      ["thread", "light"],
      ["thread", "dark"],
    ]);
  });
  test("only the first shot builds", () => {
    expect(shotArgs(SHOTS[0]!, "o.png", true)).not.toContain("--no-build");
    expect(shotArgs(SHOTS[1]!, "o.png", false)).toContain("--no-build");
  });
});

describe("readmeImages", () => {
  test("finds src and srcset under assets/screenshots only", () => {
    const html =
      '<source srcset="assets/screenshots/a.webp"><img src="assets/screenshots/b.webp"><img src="assets/brand/x.svg">';
    expect(readmeImages(html)).toEqual(["a.webp", "b.webp"]);
  });
});

describe("check", () => {
  test("clean when in sync", () => expect(run()).toBe(""));
  test("a changed input fails and names the fix", () => {
    expect(run({ hashOf: (p) => (p === "b" ? "9" : hashOf(p)) })).toContain("mise run readme:shots");
  });
  test("a missing input fails", () => expect(run({ inputs: ["a", "zzz"] })).toContain("zzz"));
  test("a README image the task does not make fails", () => {
    expect(run({ readme: `${readme}<img src="assets/screenshots/hand.png">` })).toContain("hand.png");
  });
  test("a shot the README does not show fails", () => expect(run({ readme: "" })).toContain(files[0]!));
  test("a missing or oversized image fails", () => {
    expect(run({ size: () => null })).toContain("missing");
    expect(run({ size: () => 10_000_000 })).toContain("over");
  });
});
