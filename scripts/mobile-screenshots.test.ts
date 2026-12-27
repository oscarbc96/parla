import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const read = (path: string) => readFileSync(join(root, path), "utf8");
const workflow = () => Bun.YAML.parse(read(".github/workflows/mobile-screenshots.yml")) as any;
const tasks = ["mobile/ios-screenshots", "mobile/android-screenshots"];
const routes = ["welcome", "service", "signin:native", "sidebar", "channel", "thread", "profile", "appearance"];

describe("mobile screenshots", () => {
  test("only a manual run renders them, read-only", () => {
    const yml = workflow();
    expect(Object.keys(yml.on)).toEqual(["workflow_dispatch"]);
    expect(yml.permissions).toEqual({ contents: "read" });
  });

  test("one job per app, each running its task and uploading its pictures", () => {
    const jobs = workflow().jobs;
    expect(Object.keys(jobs)).toEqual(["ios", "android"]);
    for (const [name, job] of Object.entries<any>(jobs)) {
      const runs = job.steps.map((s: any) => s.run ?? "").join("\n");
      expect(runs).toContain(`mise run mobile:${name}-screenshots`);
      const upload = job.steps.find((s: any) => s.uses?.startsWith("actions/upload-artifact@"));
      expect(upload.with.name).toBe(`mobile-screenshots-${name}`);
      expect(upload.with["if-no-files-found"]).toBe("error");
    }
  });

  test("both apps render every main screen in light and dark", () => {
    for (const task of tasks) {
      const script = read(`mise-tasks/${task}`);
      for (const route of routes) expect(script).toContain(` ${route}`);
      expect(script).toContain("light dark");
    }
    expect(read("mise-tasks/mobile/ios-screenshots")).toContain(" picker");
  });

  test("the docs say how to run it", () => {
    for (const doc of ["CONTRIBUTING.md", "docs/mobile.md"]) {
      expect(read(doc)).toContain("gh workflow run mobile-screenshots.yml --ref");
    }
  });
});
