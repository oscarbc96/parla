// Two members in the browser app against a fixture server (mise-tasks/web/call-smoke).
// Each member is a browser context of its own (own sessionStorage) with the
// fake camera and microphone Chrome offers. The tab is seeded the way a
// finished sign-in leaves it (the account list and the tokens; the fixture's
// development token is the access token), so no mail or password is involved.
//
// Checks, in order:
//   1. the app boots to the conversation and fetched no call module (lazy);
//   2. after the Call click (alice starts, bob joins) the call module, the
//      relay websocket and the end-to-end encryption requests are fetched and
//      `.call-stage` exists, for both members;
//   3. with the camera on the stage holds tiles;
//   4. Leave removes the stage; the browser console has no errors (the 409 on
//      the shared MLS group is how a second member joins the existing group).
// The app draws on a canvas; its accessibility mirror (switched on through
// localStorage) has a labelled button per control, and a click goes to the
// centre of that button's box, so no coordinate is fixed.
import { mkdirSync } from "node:fs";
import { join } from "node:path";

const [base, out] = Bun.argv.slice(2);
if (!base || !out) throw new Error("usage: web-call-smoke.ts <base> <out>");
mkdirSync(out, { recursive: true });
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const fail = (m: string): never => {
  throw new Error(`web-call-smoke: ${m}`);
};

const api = async (token: string, path: string) => {
  const r = await fetch(`${base}${path}`, { headers: { authorization: `Bearer ${token}` } });
  if (!r.ok) fail(`${path}: ${r.status}`);
  return r.json() as Promise<any>;
};
const sessionOf = async (token: string) => api(token, "/v1/session");
const first = await sessionOf("tok1");
const ws = String(first.workspaces?.[0]?.id ?? fail("the fixture has no workspace"));
const boot = await api("tok1", `/v1/workspaces/${ws}/bootstrap`);
const conv = String(
  (boot.conversations ?? []).find((c: any) => c.name === "general")?.id ?? fail("no general conversation"),
);

const proc = Bun.spawn(
  [
    chrome, "--headless=new", "--hide-scrollbars", "--lang=en-US", "--remote-debugging-port=0",
    "--user-data-dir=" + join(out, "profile"), "--enable-unsafe-webgpu",
    "--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream",
    "--window-size=1280,800", "about:blank",
  ],
  { stdout: "ignore", stderr: "pipe" },
);
const endpoint = await (async () => {
  const reader = proc.stderr.getReader();
  let text = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return fail("Chrome exited: " + text);
    text += new TextDecoder().decode(value);
    const m = text.match(/DevTools listening on (ws:\/\/\S+)/);
    if (m) return m[1];
  }
})();
const browser = new WebSocket(endpoint);
await new Promise((r) => (browser.onopen = r));
let next = 1;
const pending = new Map<number, (m: any) => void>();
const listeners: ((m: any) => void)[] = [];
browser.onmessage = (e) => {
  const m = JSON.parse(String(e.data));
  pending.get(m.id)?.(m);
  for (const l of listeners) l(m);
};
const send = (method: string, params: object = {}, sessionId?: string) =>
  new Promise<any>((resolve, reject) => {
    const id = next++;
    pending.set(id, (m) => (m.error ? reject(new Error(`${method}: ${m.error.message}`)) : resolve(m.result)));
    browser.send(JSON.stringify({ id, method, params, sessionId }));
  });

async function member(handle: string, token: string, userId: string) {
  const { browserContextId } = await send("Target.createBrowserContext");
  const { targetId } = await send("Target.createTarget", { url: "about:blank", browserContextId });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  const at = (m: string, p: object = {}) => send(m, p, sessionId);
  const fetched: string[] = [];
  const console_: string[] = [];
  // The page's session and the sessions of its workers, so a
  // policy violation inside one is seen too.
  const sessions = new Set<string>([sessionId]);
  const attach = (sid: string) =>
    send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true }, sid).catch(() => {});
  listeners.push((m) => {
    if (m.method === "Target.attachedToTarget" && sessions.has(m.sessionId)) {
      const child: string = m.params.sessionId;
      sessions.add(child);
      for (const d of ["Log.enable", "Runtime.enable"]) send(d, {}, child).catch(() => {});
      attach(child);
      send("Runtime.runIfWaitingForDebugger", {}, child).catch(() => {});
      return;
    }
    if (!sessions.has(m.sessionId)) return;
    if (m.method === "Network.requestWillBeSent") fetched.push(m.params.request.url);
    if (m.method === "Network.webSocketCreated") fetched.push(m.params.url);
    if (m.method === "Runtime.consoleAPICalled" && m.params.type !== "info") {
      console_.push(`${m.params.type}: ${m.params.args.map((a: any) => a.value ?? a.description ?? "").join(" ")}`);
    }
    if (m.method === "Runtime.exceptionThrown") console_.push(`exception: ${m.params.exceptionDetails.text} ${m.params.exceptionDetails.exception?.description ?? ""}`);
    if (m.method === "Log.entryAdded") console_.push(`log ${m.params.entry.level}: ${m.params.entry.text} ${m.params.entry.url ?? ""}`);
  });
  await at("Log.enable");
  await at("Page.enable");
  await at("Runtime.enable");
  await at("Network.enable");
  await attach(sessionId);
  // Both pages count as focused and visible: a page in the background is not
  // painted, and the app places the call stage from painting.
  await at("Emulation.setFocusEmulationEnabled", { enabled: true });
  await at("Emulation.setLocaleOverride", { locale: "en-US" });
  await at("Emulation.setUserAgentOverride", { userAgent: "Chrome", acceptLanguage: "en-US" });
  await at("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }] });
  await at("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await at("Browser.grantPermissions", { permissions: ["audioCapture", "videoCapture"], origin: base }).catch(() => {});
  const account = { accounts: [{ workspace: ws, name: handle, address: base, user_id: userId }] };
  const secret = { v: 1, access: token };
  await at("Page.addScriptToEvaluateOnNewDocument", {
    source: `try {
      localStorage.setItem("parla.web.a11y", "on");
      sessionStorage.setItem("parla.native.accounts", ${JSON.stringify(JSON.stringify(account))});
      sessionStorage.setItem("parla.native.secret.native.${ws}", ${JSON.stringify(JSON.stringify(secret))});
    } catch {}`,
  });
  await at("Page.navigate", { url: `${base}/app/#/w/${ws}/c/${conv}` });
  const until = async (expr: string, what: string, ms = 60_000) => {
    const end = Date.now() + ms;
    for (;;) {
      const r = await at("Runtime.evaluate", { expression: expr });
      if (r.result.value === true) return;
      if (Date.now() > end) fail(`${handle}: ${what}`);
      await Bun.sleep(250);
    }
  };
  await until(`document.getElementById("boot") === null`, "the app did not boot");
  await Bun.sleep(1500);
  if (fetched.some((u) => u.includes("/call/assets/"))) fail(`${handle}: the call module loaded before a join`);
  return { handle, at, fetched, console_, until };
}

try {
  const a = await member("alice", "tok1", first.user.id);
  const b = await member("bob", "tok2", (await sessionOf("tok2")).user.id);
  console.log("web-call-smoke: both members booted, no call module fetched");
  for (const m of [a, b]) {
    const { data } = await m.at("Page.captureScreenshot", { format: "png" });
    await Bun.write(join(out, `${m.handle}-booted.png`), Buffer.from(data, "base64"));
  }
  const shot = async (m: any, name: string) => {
    const { data } = await m.at("Page.captureScreenshot", { format: "png" });
    await Bun.write(join(out, `${m.handle}-${name}.png`), Buffer.from(data, "base64"));
  };
  const click = async (m: any, x: number, y: number) => {
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
      await m.at("Input.dispatchMouseEvent", { type, x, y, button: "left", clickCount: 1 });
    }
  };
  const stage = (m: any) =>
    m.at("Runtime.evaluate", {
      returnByValue: true,
      expression: `JSON.stringify((() => {
        const s = document.querySelector(".call-stage");
        return s && { tiles: Number(s.dataset.tiles), media: s.querySelectorAll("video, canvas").length, placed: s.hasAttribute("data-placed") };
      })())`,
    }).then((r: any) => JSON.parse(r.result.value) as { tiles: number; media: number; placed: boolean } | null);
  const urls = (m: any, re: RegExp) => m.fetched.filter((u: string) => re.test(u));
  const waitFor = async (m: any, what: string, ok: () => Promise<boolean> | boolean, ms = 30_000, seen?: () => Promise<unknown>) => {
    const end = Date.now() + ms;
    while (!(await ok())) {
      if (Date.now() > end) fail(`${m.handle}: ${what}${seen ? ` (saw ${JSON.stringify(await seen())})` : ""}`);
      await Bun.sleep(250);
    }
  };
  const MODULE = /\/call\/assets\/parla_web_call_bg-.*\.wasm/;
  const RELAY = /^ws:\/\/[^/]+\/v1\/media\//;
  const E2EE = /\/e2ee\/(group|key-packages)/;
  // The accessibility mirror (seeded on in the page's localStorage) holds a
  // button element per control, labelled as the app labels it; its box is the
  // control's, so a click lands on the control wherever the layout puts it.
  const controls = (m: any) =>
    m.at("Runtime.evaluate", {
      returnByValue: true,
      expression: `JSON.stringify([...document.querySelectorAll('[role="button"], button')].map((e) => {
        const r = e.getBoundingClientRect();
        return { label: e.getAttribute("aria-label") ?? e.textContent ?? "", x: r.x + r.width / 2, y: r.y + r.height / 2, w: r.width, h: r.height };
      }))`,
    }).then((r: any) => JSON.parse(r.result.value) as { label: string; x: number; y: number; w: number; h: number }[]);
  const pressControl = async (m: any, label: RegExp) => {
    let all: Awaited<ReturnType<typeof controls>> = [];
    await waitFor(m, `no control labelled ${label}`, async () => {
      all = await controls(m);
      return all.some((c) => label.test(c.label) && c.w > 1 && c.h > 1);
    }, 15_000, async () => all.map((c) => c.label));
    const c = all.find((c) => label.test(c.label) && c.w > 1 && c.h > 1)!;
    await click(m, c.x, c.y);
  };

  // Alice starts the call, bob joins it.
  for (const m of [a, b]) {
    // "Call" where none runs (the header also offers "Start a webinar"), "Join call" where one does.
    await pressControl(m, /^(call|join call)$/i);
    await waitFor(m, "the call module was not fetched after the join click", () => urls(m, MODULE).length > 0);
    await waitFor(m, "no relay connection", () => urls(m, RELAY).length > 0);
    await waitFor(m, "no end-to-end encryption request", () => urls(m, E2EE).length > 0);
    await waitFor(m, "no call stage in the page", async () => (await stage(m)) !== null);
    console.log(`${m.handle}: module fetched, relay and e2ee requests made, stage present`);
    if (m === a) await Bun.sleep(1500);
  }
  await Bun.sleep(4000);
  for (const m of [a, b]) await shot(m, "in-call");

  // Both turn the camera on (Chrome's fake device): the stage shows tiles.
  for (const m of [a, b]) await pressControl(m, /^start video$/i);
  for (const m of [a, b]) {
    await waitFor(m, "fewer than two tiles, two videos (own and the peer's) or an unplaced stage after both cameras were turned on", async () => {
      const s = await stage(m);
      return (s?.tiles ?? 0) >= 2 && s!.media >= 2 && s!.placed;
    }, 30_000, () => stage(m));
    console.log(`${m.handle}: stage`, await stage(m));
  }
  await Bun.sleep(3000);
  for (const m of [a, b]) await shot(m, "camera");

  // Leaving removes the stage.
  for (const m of [a, b]) {
    await pressControl(m, /^leave$/i);
    await waitFor(m, "the stage stayed after leaving", async () => (await stage(m)) === null);
    await shot(m, "left");
    console.log(`${m.handle}: left, stage removed`);
  }
  const errors = (m: any) =>
    m.console_.filter((l: string) => /error|exception|violates|refused/i.test(l) && !/\b409\b.*e2ee\/group/.test(l));
  for (const m of [a, b]) {
    const bad = errors(m);
    if (bad.length) fail(`${m.handle}: console errors\n${bad.join("\n")}`);
  }
  console.log("browser console (expected 409 on the shared MLS group aside) clean");
  console.log("web-call-smoke: ok");
} finally {
  browser.close();
  proc.kill();
}
