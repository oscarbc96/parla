import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  composerText,
  contentType,
  fixtureEnv,
  devTokensEnv,
  distPath,
  fillIndex,
  fixtureMessages,
  seedScript,
  settled,
  storageEntries,
} from "./web-shots-lib";

const info = {
  address: "http://127.0.0.1:9",
  token: "tok-alice",
  session: { user: { id: "u_1" }, workspaces: [{ id: "w_1", name: "Demo" }] },
};

test("the dev tokens are the server's handle=token list", () => {
  expect(devTokensEnv()).toBe("alice=tok-alice,bob=tok-bob");
});

test("the seeded tab holds the account row and the tokens the app reads", () => {
  const e = storageEntries(info);
  expect(Object.keys(e)).toEqual(["parla.native.accounts", "parla.native.secret.native.w_1"]);
  expect(Object.keys(e)[1]!.startsWith("parla.native.secret.native.")).toBe(true);
  expect(JSON.parse(e["parla.native.accounts"]!)).toEqual({
    accounts: [{ workspace: "w_1", name: "Demo", address: "http://127.0.0.1:9", user_id: "u_1" }],
  });
  expect(JSON.parse(e["parla.native.secret.native.w_1"]!)).toEqual({ v: 1, access: "tok-alice" });
});

test("a token without a workspace is refused", () => {
  expect(() => storageEntries({ ...info, session: { user: { id: "u" }, workspaces: [] } })).toThrow();
});

test("the seed script writes every entry and survives a blocked storage", () => {
  const s = seedScript({ a: "x'\"y" });
  expect(s).toContain("sessionStorage.setItem");
  expect(s).toContain(JSON.stringify({ a: "x'\"y" }));
  expect(s).toContain("catch");
  expect(() => new Function(s)).not.toThrow();
});

test("the fixture talks as the two dev users and stays generic", () => {
  expect(fixtureMessages.length).toBeGreaterThan(3);
  for (const m of fixtureMessages) expect(["alice", "bob"]).toContain(m.as);
});

test("content types cover the dist files", () => {
  expect(contentType("assets/a.wasm")).toBe("application/wasm");
  expect(contentType("index.html")).toBe("text/html; charset=utf-8");
  expect(contentType("assets/Inter-Bold-1.ttf")).toBe("font/ttf");
  expect(contentType("noext")).toBe("application/octet-stream");
});

test("the page placeholders are filled for the origin", () => {
  expect(fillIndex('<a href="@BASE@x"> @PATH@ @BASE@', "http://h:1")).toBe(
    '<a href="http://h:1/app/x"> /app/ http://h:1/app/',
  );
});

test("only paths under /app/ map to dist files", () => {
  expect(distPath("/app/")).toBe("index.html");
  expect(distPath("/app")).toBe("index.html");
  expect(distPath("/app/assets/x.js")).toBe("assets/x.js");
  expect(distPath("/v1/session")).toBeNull();
  expect(distPath("/app/../secret")).toBeNull();
  expect(distPath("/application")).toBeNull();
});

test("two equal captures mean the canvas settled", () => {
  expect(settled(null, "a")).toBe(false);
  expect(settled("a", "b")).toBe(false);
  expect(settled("a", "a")).toBe(true);
});

test("the seed script sets key then value on sessionStorage and never touches localStorage", () => {
  const calls: [string, string][] = [];
  const sessionStorage = { setItem: (k: string, v: string) => void calls.push([k, v]) };
  const localStorage = {
    setItem: () => {
      throw new Error("localStorage used");
    },
  };
  new Function("sessionStorage", "localStorage", seedScript({ k1: "v1", k2: "v2" }))(sessionStorage, localStorage);
  expect(calls).toEqual([
    ["k1", "v1"],
    ["k2", "v2"],
  ]);
});

test("the storage keys match what the web provider writes", () => {
  const src = readFileSync(join(import.meta.dir, "../crates/providers/native/web/src/storage.rs"), "utf8");
  expect(src).toContain('const INDEX_KEY: &str = "parla.native.accounts";');
  expect(src).toContain('format!("parla.native.secret.{}.{}", ws.provider.0, ws.id.0)');
  const e = storageEntries(info);
  expect(Object.keys(e)).toEqual(["parla.native.accounts", "parla.native.secret.native.w_1"]);
});

test("the script content type is javascript", () => {
  expect(contentType("assets/app.js")).toBe("text/javascript");
});

test("settled never matches a first capture, even an empty one", () => {
  expect(settled(null, "")).toBe(false);
});

test("the fixture speaks in a fixed order", () => {
  expect(fixtureMessages.map((m) => m.as)).toEqual(["bob", "alice", "bob", "alice", "bob"]);
  expect(composerText.length).toBeGreaterThan(10);
});

test("the fixture server does not inherit PARLA_SERVER_* or other variables", () => {
  const env = fixtureEnv(
    { PATH: "/bin", HOME: "/h", PARLA_SERVER_CONFIG: "/real", PARLA_SERVER_DATABASE_URL: "x", AWS_SECRET: "s" },
    { PARLA_SERVER_ADDR: "127.0.0.1:1" },
  );
  expect(env).toEqual({ PATH: "/bin", HOME: "/h", PARLA_SERVER_ADDR: "127.0.0.1:1" });
});
