// Headless screenshots of the browser app (apps/web/dist, from `mise run
// web:build`) into target/web-shots/. Needs Chrome (CHROME=<path> overrides the
// macOS default).
//
// Signed out (static files, no account): sign-in and the page a browser without
// WebGPU and WebGL shows, light and dark.
//
// Signed in (a fixture server): a local Parla Server started with two dev
// tokens (alice, bob), a minimal environment and an empty data directory under target/web-shots, which seeds its demo
// workspace (alice, bob, carol; general, random, leads). The script adds a few
// messages to general through the public API, then opens the app with the
// session seeded into sessionStorage the way the app stores it (no form, no
// test-only route), and captures the channel list, history and composer, and a typed message, light and dark. The page is the worktree's
// apps/web/dist, handed to Chrome for /app/ requests (so the shots always show
// the dist you just built, not what the server binary embedded); everything
// else (API, events) goes to the server. The server binary is
// PARLA_SERVER_BIN, else apps/server/target/{debug,release}/parla-server (it
// need not embed the web client). Message times are the run's clock and the
// ids are random: the layout is the same from run to run, the clock text is not.
import { mkdirSync, existsSync, readFileSync, mkdtempSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import {
  DEV_TOKENS,
  contentType,
  devTokensEnv,
  distPath,
  composerText,
  fillIndex,
  fixtureEnv,
  fixtureMessages,
  seedScript,
  settled,
  storageEntries,
} from "./web-shots-lib";

const root = resolve(import.meta.dir, "..");
const dist = join(root, "apps/web/dist");
const out = join(root, "target/web-shots");
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
if (!existsSync(join(dist, "index.html"))) throw new Error("run `mise run web:build` first");
if (!existsSync(chrome)) throw new Error(`Chrome not found at ${chrome}; set CHROME`);
mkdirSync(out, { recursive: true });

// Cleanup: every step guarded so one failure does not skip the rest; also run on SIGINT/SIGTERM.
const cleanups: Array<() => unknown> = [];
let cleaning: Promise<void> | null = null;
function cleanup(): Promise<void> {
  return (cleaning ??= (async () => {
    for (const step of cleanups.splice(0).reverse()) {
      try {
        await step();
      } catch {}
    }
  })());
}
for (const sig of ["SIGINT", "SIGTERM"] as const) {
  process.on(sig, () => void cleanup().finally(() => process.exit(sig === "SIGINT" ? 130 : 143)));
}
const withTimeout = <T>(p: Promise<T>, ms: number, what: string): Promise<T> =>
  new Promise<T>((resolve, reject) => {
    const t = setTimeout(() => reject(new Error(`${what}: timed out after ${ms} ms`)), ms);
    p.then(
      (v) => (clearTimeout(t), resolve(v)),
      (e) => (clearTimeout(t), reject(e)),
    );
  });

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(req) {
    // The server serves the app at /app/; here the files are at the root.
    const path = new URL(req.url).pathname.replace(/^\/app(?=\/)/, "");
    if (path === "/") {
      // The server fills the page's base the way it would behind this address.
      const html = fillIndex(readFileSync(join(dist, "index.html"), "utf8"), `http://127.0.0.1:${server.port}`);
      return new Response(html, { headers: { "content-type": "text/html; charset=utf-8" } });
    }
    return new Response(Bun.file(join(dist, path)), { headers: { "content-type": contentType(path) } });
  },
});

cleanups.push(() => server.stop(true));

// Chrome DevTools protocol over one WebSocket: emulate the colour scheme and
// the language, hide WebGPU and WebGL from the page for the unsupported shot,
// wait for the loader to leave (or the page's own failure words), then capture.
const proc = Bun.spawn(
  [
    chrome,
    "--headless=new",
    "--hide-scrollbars",
    "--lang=en-US",
    "--remote-debugging-port=0",
    "--user-data-dir=" + join(out, "profile"),
    "--enable-unsafe-webgpu",
    "--enable-unsafe-swiftshader",
    "--use-angle=swiftshader",
    "--no-sandbox",
    // The page and the fixture server are both loopback: Chrome would block the event socket.
    "--disable-features=LocalNetworkAccessChecks,BlockInsecurePrivateNetworkRequests",
    "--window-size=1280,800",
    "about:blank",
  ],
  { stdout: "ignore", stderr: "pipe" },
);
cleanups.push(() => proc.kill());

let nextId = 1;
type Pending = { method: string; resolve: (v: any) => void; reject: (e: Error) => void; timer: Timer };
const waiting = new Map<number, Pending>();
const events = new Set<(m: any) => void>();
let browser: WebSocket;
const failAll = (why: string) => {
  for (const [id, p] of waiting) {
    clearTimeout(p.timer);
    p.reject(new Error(`${p.method}: ${why}`));
    waiting.delete(id);
  }
};
const send = (method: string, params: object = {}, sessionId?: string) =>
  new Promise<any>((resolve, reject) => {
    const id = nextId++;
    const timer = setTimeout(() => {
      waiting.delete(id);
      reject(new Error(`${method}: no answer from Chrome in 30 s`));
    }, 30_000);
    waiting.set(id, { method, resolve, reject, timer });
    try {
      browser.send(JSON.stringify({ id, method, params, sessionId }));
    } catch (e) {
      clearTimeout(timer);
      waiting.delete(id);
      reject(e as Error);
    }
  });

async function connectChrome() {
  const endpoint = await withTimeout(
    (async () => {
      const reader = proc.stderr.getReader();
      let text = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) throw new Error("Chrome exited: " + text);
        text += new TextDecoder().decode(value);
        const m = text.match(/DevTools listening on (ws:\/\/\S+)/);
        if (m) return m[1]!;
      }
    })(),
    30_000,
    "Chrome DevTools endpoint",
  );
  browser = new WebSocket(endpoint);
  cleanups.push(() => browser.close());
  await withTimeout(
    new Promise<void>((resolve, reject) => {
      browser.onopen = () => resolve();
      browser.onerror = () => reject(new Error("the DevTools socket failed to open"));
    }),
    30_000,
    "DevTools socket",
  );
  browser.onerror = () => failAll("the DevTools socket failed");
  browser.onclose = () => failAll("the DevTools socket closed");
  browser.onmessage = (e) => {
    const m = JSON.parse(String(e.data));
    if (m.id !== undefined) {
      const p = waiting.get(m.id);
      if (!p) return;
      waiting.delete(m.id);
      clearTimeout(p.timer);
      if (m.error) p.reject(new Error(`${p.method}: ${m.error.message}`));
      else p.resolve(m.result);
    } else for (const f of events) f(m);
  };
}

type Page = {
  at: (m: string, p?: object) => Promise<any>;
  /** Listens to this tab's events only; removed when the tab closes. */
  on: (f: (m: any) => void) => void;
  close: () => Promise<void>;
};

/** A tab at 1280x800 with the colour scheme and language emulated. */
async function openTab(scheme: "light" | "dark"): Promise<Page> {
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  const at = (m: string, p: object = {}) => send(m, p, sessionId);
  await at("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await at("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
  await at("Emulation.setLocaleOverride", { locale: "en-US" });
  await at("Emulation.setTimezoneOverride", { timezoneId: "UTC" });
  await at("Emulation.setUserAgentOverride", { userAgent: "Chrome", acceptLanguage: "en-US" });
  await at("Page.enable");
  const mine = new Set<(m: any) => void>();
  const on = (f: (m: any) => void) => {
    const g = (m: any) => {
      if (m.sessionId === sessionId) f(m);
    };
    mine.add(g);
    events.add(g);
  };
  return {
    at,
    on,
    close: async () => {
      for (const g of mine) events.delete(g);
      mine.clear();
      await send("Target.closeTarget", { targetId });
    },
  };
}

async function save(page: Page, name: string) {
  const { data } = await page.at("Page.captureScreenshot", { format: "png" });
  await Bun.write(join(out, `${name}.png`), Buffer.from(data, "base64"));
  console.log(`web-shots: ${name}.png`);
}

/** Signed out: the first-run screens, from the static files. */
async function signedOutShot(name: string, scheme: "light" | "dark", supported: boolean) {
  const page = await openTab(scheme);
  if (!supported) {
    await page.at("Page.addScriptToEvaluateOnNewDocument", {
      source: `delete Navigator.prototype.gpu;
        Object.defineProperty(navigator, "gpu", { value: undefined, configurable: true });
        HTMLCanvasElement.prototype.getContext = () => null;`,
    });
  }
  await page.at("Page.navigate", { url: `http://127.0.0.1:${server.port}/` });
  // The app draws after the wasm and the fonts load: poll the page, not the app.
  const deadline = Date.now() + (supported ? 60_000 : 8_000);
  for (;;) {
    const r = await page.at("Runtime.evaluate", {
      expression: supported
        ? `document.getElementById("boot") === null`
        : `(document.getElementById("boot")?.dataset.state ?? "") === "unsupported"`,
    });
    if (r.result.value === true) break;
    if (Date.now() > deadline) {
      const now = await page.at("Runtime.evaluate", { expression: `String(navigator.gpu) + " | " + document.body.innerHTML.slice(0, 300)` });
      throw new Error(`${name}: the page did not settle: ${JSON.stringify(now.result.value)}`);
    }
    await Bun.sleep(250);
  }
  await Bun.sleep(1000);
  await save(page, name);
  await page.close();
}

// ---- Signed in: a fixture server ----

const serverBin = (() => {
  const given = process.env.PARLA_SERVER_BIN;
  if (given) {
    if (!existsSync(given)) throw new Error(`PARLA_SERVER_BIN is set but the path is missing: ${given}`);
    return given;
  }
  for (const profile of ["debug", "release"]) {
    const p = join(root, "apps/server/target", profile, "parla-server");
    if (existsSync(p)) return p;
  }
  return null;
})();

async function freePort(): Promise<number> {
  const l = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {} } });
  const port = l.port;
  l.stop(true);
  return port;
}

type Fixture = { origin: string; token: string; workspace: string; general: string; entries: Record<string, string> };

/**
 * Starts the fixture server and seeds the conversation; `stop` ends it. It gets a
 * minimal environment, never the caller's: an exported PARLA_SERVER_CONFIG or a
 * storage URL must not point the fixture at a real store.
 */
async function startFixture(): Promise<{ fixture: Fixture; stop: () => Promise<void> }> {
  if (!serverBin) {
    throw new Error(
      "no Parla Server binary: set PARLA_SERVER_BIN, or build one (`cargo build -p parla_server` in apps/server; the web-client feature is not needed)",
    );
  }
  const data = mkdtempSync(join(out, "fixture-"));
  const port = await freePort();
  const origin = `http://127.0.0.1:${port}`;
  const proc = Bun.spawn([serverBin], {
    cwd: data,
    env: fixtureEnv(process.env, {
      PARLA_SERVER_DEV_TOKENS: devTokensEnv(),
      PARLA_SERVER_DATA_DIR: join(data, "data"),
      PARLA_SERVER_ADDR: `127.0.0.1:${port}`,
      PARLA_SERVER_PUBLIC_URL: origin,
      PARLA_SERVER_LOG_LEVEL: "warn",
    }),
    stdout: "ignore",
    stderr: "pipe",
  });
  let stderr = "";
  void (async () => {
    const dec = new TextDecoder();
    try {
      for await (const chunk of proc.stderr) stderr = (stderr + dec.decode(chunk)).slice(-2000);
    } catch {}
  })();
  let exited: number | null = null;
  void proc.exited.then((code) => (exited = code));
  const stop = async () => {
    try {
      proc.kill();
      const done = await Promise.race([proc.exited.then(() => true), Bun.sleep(5000).then(() => false)]);
      if (!done) proc.kill("SIGKILL");
    } catch {}
    rmSync(data, { recursive: true, force: true });
  };
  cleanups.push(stop);
  try {
    const call = async (token: string, path: string, init: RequestInit = {}) => {
      const r = await fetch(origin + path, {
        ...init,
        signal: AbortSignal.timeout(15_000),
        headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
      });
      if (!r.ok) throw new Error(`${path}: ${r.status} ${await r.text()}`);
      return r.json() as Promise<any>;
    };
    // Ready when the server answers (it opens its store first); bounded, and it must stay up.
    const ready = Date.now() + 30_000;
    for (;;) {
      if (exited !== null) throw new Error(`the fixture server exited (${exited}) before it was ready: ${stderr.trim()}`);
      if (await fetch(origin + "/.well-known/parla", { signal: AbortSignal.timeout(2000) }).then((r) => r.ok, () => false)) break;
      if (Date.now() > ready) throw new Error(`the fixture server did not start: ${stderr.trim()}`);
      await Bun.sleep(100);
    }
    const token = DEV_TOKENS.alice;
    const session = await call(token, "/v1/session");
    const workspace: string = session.workspaces[0].id;
    const list = await call(token, `/v1/workspaces/${workspace}/conversations`);
    const general = (list.items as any[]).find((c) => c.name === "general")?.id as string;
    if (!general) throw new Error("the demo workspace has no general channel");
    const bobId: string = (await call(DEV_TOKENS.bob, "/v1/session")).user.id;
    const random = (list.items as any[]).find((c) => c.name === "random")?.id as string;
    const t = (text: string, style?: object) => ({ type: "text", text, ...(style ? { style } : {}) });
    const rich = [
      [
        { type: "paragraph", inlines: [t("Release is "), t("ready", { bold: true }), t(", "), t("not urgent", { italic: true }), t(", run "), t("mise run build", { code: true }), t(" first. "), { type: "user", id: bobId }, t(" see "), { type: "conversation", id: random }, t(" and "), { type: "link", url: "https://example.org/notes", inlines: [t("the notes")] }] },
        { type: "list", style: "bullet", items: [{ inlines: [t("keep them short")] }, { inlines: [t("say what to try")] }] },
      ],
      [
        { type: "quote", blocks: [{ type: "paragraph", inlines: [t("The build is green again.")] }] },
        { type: "code", language: "sh", text: "git pull\nmise run test" },
      ],
    ];
    const post = (as: string, blocks: unknown[]) =>
      call(as, `/v1/workspaces/${workspace}/conversations/${general}/messages`, { method: "POST", body: JSON.stringify({ content: { blocks } }) });
    for (const m of fixtureMessages.slice(0, 1)) {
      await call(DEV_TOKENS[m.as], `/v1/workspaces/${workspace}/conversations/${general}/messages`, {
        method: "POST",
        body: JSON.stringify({ text: m.text }),
      });
    }
    await post(DEV_TOKENS.alice, rich[0]!);
    await post(DEV_TOKENS.bob, rich[1]!);
    const entries = storageEntries({ address: origin, session, token });
    return { fixture: { origin, token, workspace, general, entries }, stop };
  } catch (e) {
    await stop();
    throw e;
  }
}

/**
 * Opens the app signed in on `general` and waits until it has drawn: the page
 * left its loader, the channel's history came back from the server, and two
 * captures in a row are identical (the canvas stopped changing).
 */
async function openSignedIn(f: Fixture, scheme: "light" | "dark"): Promise<Page> {
  const page = await openTab(scheme);
  await page.at("Network.enable");
  const historyUrl = `/conversations/${f.general}/messages`;
  const asked = new Map<string, string>();
  let historyDone = false;
  const watch = (m: any) => {
    if (m.method === "Network.requestWillBeSent" && String(m.params.request.url).includes(historyUrl)) {
      asked.set(m.params.requestId, m.params.request.url);
    }
    if (m.method === "Network.loadingFinished" && asked.has(m.params.requestId)) historyDone = true;
  };
  page.on(watch);
  // A panic in the app stops its window drawing: fail with its message instead of
  // capturing the loader.
  let panic: string | null = null;
  await page.at("Runtime.enable");
  page.on((m) => {
    if (m.method !== "Runtime.consoleAPICalled") return;
    const text = m.params.args.map((a: any) => a.value ?? a.description ?? "").join(" ");
    if (text.includes("panicked at")) panic ??= text.split("\n").slice(0, 2).join(" ").slice(0, 300);
  });
  if (process.env.WEB_SHOTS_DEBUG) {
    await page.at("Log.enable");
    page.on((m) => {
      if (m.method === "Runtime.consoleAPICalled") console.log("console:", m.params.args.map((a: any) => a.value ?? a.description).join(" ").slice(0, 400));
      if (m.method === "Log.entryAdded") console.log("log:", m.params.entry.text, m.params.entry.url ?? "");
      if (m.method === "Network.requestWillBeSent") console.log("req:", m.params.request.method, m.params.request.url);
      if (m.method === "Network.responseReceived") console.log("res:", m.params.response.status, m.params.response.url);
    });
  }
  // Chrome serves the worktree's dist for /app/ requests; the server gets the rest.
  await page.at("Fetch.enable", { patterns: [{ urlPattern: `${f.origin}/app/*`, requestStage: "Request" }] });
  const serve = async (m: any) => {
    if (m.method !== "Fetch.requestPaused") return;
    const { requestId, request } = m.params;
    const rel = distPath(new URL(request.url).pathname);
    const file = rel && Bun.file(join(dist, rel));
    if (!rel || !file || !(await file.exists())) {
      await page.at("Fetch.fulfillRequest", { requestId, responseCode: 404, body: "" }).catch(() => {});
      return;
    }
    const bytes =
      rel === "index.html" ? Buffer.from(fillIndex(await file.text(), f.origin)) : Buffer.from(await file.arrayBuffer());
    await page
      .at("Fetch.fulfillRequest", {
        requestId,
        responseCode: 200,
        responseHeaders: [{ name: "content-type", value: contentType(rel) }],
        body: bytes.toString("base64"),
      })
      .catch(() => {});
  };
  page.on(serve);
  await page.at("Page.addScriptToEvaluateOnNewDocument", { source: seedScript(f.entries) });
  // Headless Linux WebGPU panics on createBuffer: draw with WebGL2.
  await page.at("Page.addScriptToEvaluateOnNewDocument", { source: `Object.defineProperty(navigator, "gpu", { value: undefined, configurable: true });` });
  await page.at("Page.navigate", { url: `${f.origin}/app/#/w/${f.workspace}/c/${f.general}` });

  const deadline = Date.now() + 90_000;
  const fail = async (why: string) => {
    const now = await page.at("Runtime.evaluate", { expression: `document.body.innerHTML.slice(0, 300)` });
    throw new Error(`signed-in ${scheme}: ${why}${panic ? `; the app panicked: ${panic}` : ""}: ${JSON.stringify(now.result.value)}`);
  };
  while ((await page.at("Runtime.evaluate", { expression: `document.getElementById("boot") === null` })).result.value !== true) {
    if (Date.now() > deadline) await fail("the page did not leave its loader");
    await Bun.sleep(250);
  }
  while (!historyDone) {
    if (panic || Date.now() > deadline) await fail("the channel history did not load");
    await Bun.sleep(100);
  }
  await settle(page, deadline, fail);
  if (panic) await fail("the app stopped");
  return page;
}

/** Captures until two in a row match: the canvas has stopped changing. */
async function settle(page: Page, deadline: number, fail: (why: string) => Promise<void>) {
  let previous: string | null = null;
  for (;;) {
    const { data } = await page.at("Page.captureScreenshot", { format: "png" });
    if (settled(previous, data)) return;
    previous = data;
    if (Date.now() > deadline) await fail("the canvas kept changing");
    await Bun.sleep(300);
  }
}

async function signedInShots(f: Fixture) {
  for (const scheme of ["light", "dark"] as const) {
    const list = await openSignedIn(f, scheme);
    await save(list, `signed-in-${scheme}`);
    // GPUI on the web takes input through a hidden textarea, once the document has focus.
    await list.at("Emulation.setFocusEmulationEnabled", { enabled: true });
    await list.at("Page.bringToFront");
    for (const type of ["mousePressed", "mouseReleased"]) {
      await list.at("Input.dispatchMouseEvent", { type, x: 780, y: 724, button: "left", clickCount: 1 });
    }
    await Bun.sleep(300);
    for (const ch of composerText) {
      await list.at("Input.dispatchKeyEvent", { type: "keyDown", key: ch, text: ch });
      await list.at("Input.dispatchKeyEvent", { type: "keyUp", key: ch });
    }
    await Bun.sleep(500);
    await settle(list, Date.now() + 30_000, async (why) => {
      throw new Error(`signed-in ${scheme} composer: ${why}`);
    });
    await save(list, `signed-in-composer-${scheme}`);
    await list.close();
  }
}

try {
  await connectChrome();
  await signedOutShot("sign-in-light", "light", true);
  await signedOutShot("sign-in-dark", "dark", true);
  await signedOutShot("unsupported-dark", "dark", false);
  await signedOutShot("unsupported-light", "light", false);
  const started = await startFixture();
  await signedInShots(started.fixture);
} finally {
  await cleanup();
}
