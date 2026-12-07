// The browser app's SBOM covers both cargo workspaces the tarball is built from: the app
// (apps/web) and the call module (apps/web/call). cargo-cyclonedx writes one file per
// workspace, so scripts/web/merge-sbom.ts folds the call module's into the app's.
import { describe, expect, test } from "bun:test";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { mergeSboms } from "./web/merge-sbom.ts";

const comp = (name: string, ref = `registry+x#${name}@1`) => ({ type: "library", "bom-ref": ref, name, version: "1" });
const app = {
  bomFormat: "CycloneDX",
  specVersion: "1.3",
  serialNumber: "urn:uuid:app",
  version: 1,
  metadata: { component: comp("parla_web", "app") },
  components: [comp("serde"), comp("parla_protocol", "path#protocol")],
  dependencies: [
    { ref: "app", dependsOn: ["registry+x#serde@1", "path#protocol"] },
    { ref: "registry+x#serde@1", dependsOn: [] },
    { ref: "path#protocol", dependsOn: [] },
  ],
};
const call = {
  ...app,
  serialNumber: "urn:uuid:call",
  metadata: { component: comp("parla_web_call", "call") },
  components: [comp("serde"), comp("parla_protocol", "path#protocol"), comp("videocall-client", "path#vc")],
  dependencies: [
    { ref: "call", dependsOn: ["path#vc", "path#protocol", "registry+x#serde@1"] },
    { ref: "path#vc", dependsOn: ["registry+x#serde@1"] },
    { ref: "registry+x#serde@1", dependsOn: [] },
    { ref: "path#protocol", dependsOn: [] },
  ],
};

describe("mergeSboms", () => {
  const m = mergeSboms(app, call) as any;
  test("keeps the app as the root and lists the call module and its crates once", () => {
    expect(m.metadata.component.name).toBe("parla_web");
    expect(m.serialNumber).toBe("urn:uuid:app");
    const names = m.components.map((c: any) => c.name).sort();
    expect(names).toEqual(["parla_protocol", "parla_web_call", "serde", "videocall-client"]);
    expect(new Set(m.components.map((c: any) => c["bom-ref"])).size).toBe(m.components.length);
  });
  test("the app depends on the call module, which keeps its own dependencies", () => {
    const dep = (ref: string) => m.dependencies.find((d: any) => d.ref === ref);
    expect(dep("app").dependsOn).toContain("call");
    expect(dep("call").dependsOn.sort()).toEqual(["path#protocol", "path#vc", "registry+x#serde@1"]);
    expect(dep("path#vc").dependsOn).toEqual(["registry+x#serde@1"]);
    expect(m.dependencies.filter((d: any) => d.ref === "path#protocol")).toHaveLength(1);
  });
  test("inputs are not modified", () => {
    expect(app.components).toHaveLength(2);
    expect(app.dependencies[0].dependsOn).not.toContain("call");
  });
});

test("the command line writes the merged file", () => {
  const dir = mkdtempSync(join(tmpdir(), "merge-sbom-"));
  writeFileSync(join(dir, "a.json"), JSON.stringify(app));
  writeFileSync(join(dir, "b.json"), JSON.stringify(call));
  const p = Bun.spawnSync(["bun", join(import.meta.dir, "web/merge-sbom.ts"), join(dir, "a.json"), join(dir, "b.json"), join(dir, "out.json")]);
  expect(p.exitCode).toBe(0);
  const out = JSON.parse(readFileSync(join(dir, "out.json"), "utf8"));
  expect(out.components.map((c: any) => c.name)).toContain("videocall-client");
  const bad = Bun.spawnSync(["bun", join(import.meta.dir, "web/merge-sbom.ts"), join(dir, "a.json")]);
  expect(bad.exitCode).toBe(2);
});
