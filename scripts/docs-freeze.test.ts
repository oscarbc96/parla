import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  applyFreezes,
  assertFreezePaths,
  buildFiles,
  decide,
  parseProtocolVersion,
  prBody,
  title,
  type Freeze,
} from "./docs-freeze";
import { checkPrBody } from "./pr-body";

const M = (o: Record<string, string>) => o;
const base = {
  ".": "0.0.8",
  "apps/server": "0.0.1",
  "apps/ios": "0.0.1",
  "apps/android": "0.0.1",
  "apps/web": "0.0.6",
  "plugins/client/giphy": "0.1.1",
};
const dec = (
  before: Record<string, string>,
  after: Record<string, string>,
  extra: Partial<Parameters<typeof decide>[0]> = {},
) => decide({ before, after, beforeProtocol: 1, afterProtocol: 1, existing: {}, ref: "AFTER", ...extra });

describe("decide", () => {
  test("desktop X.Y.0 freezes desktop X.Y", () => {
    const r = dec(base, { ...base, ".": "0.1.0" });
    expect(r.freezes).toEqual([{ section: "desktop", id: "0.1", ref: "AFTER" }]);
  });
  test("patch release is skipped", () => {
    const r = dec(base, { ...base, ".": "0.0.9" });
    expect(r.freezes).toEqual([]);
    expect(r.skips.length).toBe(1);
  });
  test("pre-release is skipped", () => {
    expect(dec(base, { ...base, ".": "0.1.0-beta.1" }).freezes).toEqual([]);
  });
  test("server", () => {
    const r = dec(base, { ...base, "apps/server": "0.2.0" });
    expect(r.freezes).toEqual([{ section: "server", id: "0.2", ref: "AFTER" }]);
  });
  test("ios with android higher freezes the android line", () => {
    const r = dec(base, { ...base, "apps/ios": "0.1.0", "apps/android": "0.3.4" });
    expect(r.freezes).toEqual([{ section: "mobile", id: "0.3", ref: "AFTER" }]);
  });
  test("two mobile apps in one push dedupe", () => {
    const r = dec(base, { ...base, "apps/ios": "0.1.0", "apps/android": "0.1.0" });
    expect(r.freezes).toEqual([{ section: "mobile", id: "0.1", ref: "AFTER" }]);
  });
  test("plugins freeze the highest line", () => {
    const after = { ...base, "plugins/client/giphy": "0.2.0", "plugins/client/klipy": "0.4.1" };
    const r = dec(base, after);
    expect(r.freezes).toEqual([{ section: "plugins", id: "0.4", ref: "AFTER" }]);
  });
  test("web is skipped", () => {
    const r = dec(base, { ...base, "apps/web": "0.1.0" });
    expect(r.freezes).toEqual([]);
    expect(r.skips[0]).toContain("apps/web");
  });
  test("unchanged versions never freeze", () => {
    expect(dec({ ...base, ".": "0.1.0" }, { ...base, ".": "0.1.0" }).freezes).toEqual([]);
  });
  test("a line already listed is skipped, refresh overrides", () => {
    const after = { ...base, ".": "0.1.0" };
    expect(dec(base, after, { existing: { desktop: ["0.1"] } }).freezes).toEqual([]);
    expect(dec(base, after, { existing: { desktop: ["0.1"] }, refresh: true }).freezes.length).toBe(1);
  });
  test("protocol bump freezes, equal or lower does not", () => {
    expect(dec(base, base, { beforeProtocol: 1, afterProtocol: 2 }).freezes).toEqual([
      { section: "protocol", id: "2", ref: "AFTER" },
    ]);
    expect(dec(base, base, { beforeProtocol: 2, afterProtocol: 2 }).freezes).toEqual([]);
    expect(dec(base, base, { beforeProtocol: 3, afterProtocol: 2 }).freezes).toEqual([]);
  });
  test("a missing before manifest freezes only from a real new line", () => {
    expect(dec(M({}), { ...base, ".": "0.1.0" }).freezes.length).toBe(1);
  });
  test("all-zero before sha plans nothing", () => {
    const r = decide({ before: null, after: { ...base, ".": "0.1.0" }, beforeProtocol: 0, afterProtocol: 5, existing: {}, ref: "A" });
    expect(r.freezes).toEqual([]);
  });
});

test("parseProtocolVersion", () => {
  expect(parseProtocolVersion("x\npub const PROTOCOL_VERSION: u32 = 7;\n")).toBe(7);
  expect(parseProtocolVersion("nothing")).toBe(0);
});

describe("paths", () => {
  test("guard accepts snapshot and versions.json only", () => {
    expect(() =>
      assertFreezePaths(["site/content/versions/server/0.1/server/a.mdx", "site/content/versions.json"]),
    ).not.toThrow();
  });
  test("guard refuses anything else", () => {
    expect(() => assertFreezePaths(["site/content/docs/a.mdx"])).toThrow();
    expect(() => assertFreezePaths(["site/content/versions/../docs/a.mdx"])).toThrow();
    expect(() => assertFreezePaths(["site/content/versions.json.bak"])).toThrow();
  });
});

const freeze: Freeze = { section: "server", id: "0.1", ref: "abc1234" };

describe("text", () => {
  test("titles", () => {
    expect(title(freeze)).toBe("chore(docs): freeze the server 0.1 docs");
    expect(title({ section: "protocol", id: "2", ref: "x" })).toBe("chore(docs): freeze the protocol v2 docs");
  });
  test("prBody passes the template check", () => {
    const changed = ["site/content/versions/server/0.1/server/a.mdx", "site/content/versions.json"];
    expect(checkPrBody({ body: prBody(freeze), title: title(freeze), changed })).toEqual([]);
  });
  test("prBody has no em dash", () => {
    expect(prBody(freeze)).not.toContain("—");
  });
});

describe("buildFiles", () => {
  test("snapshots a fixture site without touching it", () => {
    const root = mkdtempSync(join(tmpdir(), "freeze-site-"));
    mkdirSync(join(root, "content/docs/server"), { recursive: true });
    writeFileSync(join(root, "content/docs/meta.json"), JSON.stringify({ pages: ["(desktop)", "server"] }));
    writeFileSync(join(root, "content/docs/server/index.mdx"), "hello");
    const files = buildFiles(root, freeze, join(root, "content/docs"));
    expect(Object.keys(files).sort()).toEqual([
      "site/content/versions.json",
      "site/content/versions/server/0.1/server/index.mdx",
    ]);
    expect(JSON.parse(files["site/content/versions.json"]!)).toEqual({ sections: { server: ["0.1"] } });
    expect(files["site/content/versions/server/0.1/server/index.mdx"]).toBe("hello");
  });
});

function fakeFetch(opts: { refStatus?: number; commitError?: string } = {}) {
  const calls: { url: string; method: string; body: any }[] = [];
  const f = (async (url: string, init: any) => {
    const body = init?.body ? JSON.parse(init.body) : undefined;
    calls.push({ url, method: init?.method ?? "GET", body });
    if (url.endsWith("/git/refs") && init.method === "POST")
      return new Response("{}", { status: opts.refStatus ?? 201 });
    if (url.endsWith("/graphql"))
      return new Response(
        JSON.stringify(opts.commitError ? { errors: [{ message: opts.commitError }] } : { data: { createCommitOnBranch: { commit: { oid: "c1" } } } }),
        { status: 200 },
      );
    if (url.endsWith("/pulls")) return new Response(JSON.stringify({ html_url: "https://example/pr/1" }), { status: 201 });
    return new Response("{}", { status: 204 });
  }) as unknown as typeof fetch;
  return { f, calls };
}
const files = () => ({ "site/content/versions.json": "{}\n", "site/content/versions/server/0.1/server/a.mdx": "x" });

describe("applyFreezes", () => {
  test("creates the branch, commits, opens the PR", async () => {
    const { f, calls } = fakeFetch();
    const r = await applyFreezes([freeze], { repo: "o/r", base: "b0", token: "t", fetch: f, files });
    expect(r).toEqual([{ freeze, status: "opened", url: "https://example/pr/1" }]);
    expect(calls[0]!.body).toEqual({ ref: "refs/heads/docs-freeze/server-0.1", sha: "b0" });
    const input = calls[1]!.body.variables.input;
    expect(input.expectedHeadOid).toBe("b0");
    expect(input.message.headline).toBe("chore(docs): freeze the server 0.1 docs");
    expect(input.branch).toEqual({ repositoryNameWithOwner: "o/r", branchName: "docs-freeze/server-0.1" });
    expect(calls[2]!.body.base).toBe("main");
    expect(calls[2]!.body.head).toBe("docs-freeze/server-0.1");
  });
  test("422 on the ref skips without committing", async () => {
    const { f, calls } = fakeFetch({ refStatus: 422 });
    const r = await applyFreezes([freeze], { repo: "o/r", base: "b0", token: "t", fetch: f, files });
    expect(r[0]!.status).toBe("skipped");
    expect(calls.length).toBe(1);
  });
  test("a commit failure deletes the branch", async () => {
    const { f, calls } = fakeFetch({ commitError: "boom" });
    await expect(applyFreezes([freeze], { repo: "o/r", base: "b0", token: "t", fetch: f, files })).rejects.toThrow("boom");
    expect(calls.at(-1)!.method).toBe("DELETE");
  });
  test("refuses a bad path before any call", async () => {
    const { f, calls } = fakeFetch();
    await expect(
      applyFreezes([freeze], { repo: "o/r", base: "b0", token: "t", fetch: f, files: () => ({ "README.md": "x" }) }),
    ).rejects.toThrow();
    expect(calls.length).toBe(0);
  });
});
