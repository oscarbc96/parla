// Folds the CycloneDX SBOM of the call module (apps/web/call, its own cargo workspace) into
// the browser app's, so the one file shipped with the release covers every crate in the
// tarball: `bun scripts/web/merge-sbom.ts <app.json> <call.json> <out.json>`
// (mise-tasks/web/release runs it). The app stays the root; the call module becomes a
// component the app depends on. cargo-cyclonedx has no merge of its own.
import { readFileSync, writeFileSync } from "node:fs";

type Component = { "bom-ref": string; [k: string]: unknown };
type Dependency = { ref: string; dependsOn?: string[] };
type Sbom = { metadata: { component: Component }; components?: Component[]; dependencies?: Dependency[]; [k: string]: unknown };

export function mergeSboms(app: Sbom, call: Sbom): Sbom {
  const root = app.metadata.component["bom-ref"];
  const callRoot = call.metadata.component["bom-ref"];
  const components = new Map<string, Component>();
  for (const c of [...(app.components ?? []), call.metadata.component, ...(call.components ?? [])]) {
    if (!components.has(c["bom-ref"])) components.set(c["bom-ref"], c);
  }
  const deps = new Map<string, string[]>();
  for (const d of [...(app.dependencies ?? []), ...(call.dependencies ?? [])]) {
    const set = new Set([...(deps.get(d.ref) ?? []), ...(d.dependsOn ?? [])]);
    deps.set(d.ref, [...set]);
  }
  deps.set(root, [...new Set([...(deps.get(root) ?? []), callRoot])]);
  return {
    ...app,
    components: [...components.values()],
    dependencies: [...deps].map(([ref, dependsOn]) => ({ ref, dependsOn })),
  };
}

if (import.meta.main) {
  const [appFile, callFile, outFile] = process.argv.slice(2);
  if (!appFile || !callFile || !outFile) {
    console.error("usage: bun scripts/web/merge-sbom.ts <app.json> <call.json> <out.json>");
    process.exit(2);
  }
  const read = (f: string) => JSON.parse(readFileSync(f, "utf8")) as Sbom;
  writeFileSync(outFile, JSON.stringify(mergeSboms(read(appFile), read(callFile)), null, 2) + "\n");
}
