// The demo page (`mise run web:demo`, target/web-demo) in headless Chrome, served
// under /demo/ as on the site. Fails unless the invented workspace opens with no
// sign-in, the demo note links to Download, a thread opens, a typed search finds a
// message or nothing, the switcher opens, a typed message lands in the
// conversation, the page neither reads nor writes what a Parla web app kept on the
// same origin, and every request is for the page's own files. Every step runs even
// when one fails, in a light and in a dark browser. Screenshots of both:
// target/web-demo-shots/.
// Needs Chrome (CHROME=<path> overrides).
import { existsSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { foreignRequests } from "./web-demo-lib";
import { contentType, distPath } from "./web-shots-lib";

const root = resolve(import.meta.dir, "..");
const dist = join(root, "target/web-demo");
const out = join(root, "target/web-demo-shots");
const chrome =
  process.env.CHROME ??
  ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", Bun.which("google-chrome") ?? ""].find(existsSync) ??
  "";
if (!existsSync(join(dist, "index.html"))) throw new Error("run `mise run web:demo` first");
if (!chrome) throw new Error("Chrome not found; set CHROME");
mkdirSync(out, { recursive: true });

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(req) {
    const path = new URL(req.url).pathname;
    if (!path.startsWith("/demo/")) return new Response("no", { status: 404 });
    const file = distPath(path.replace(/^\/demo/, "/app"));
    if (!file) return new Response("no", { status: 404 });
    return new Response(Bun.file(join(dist, file)), { headers: { "content-type": contentType(file) } });
  },
});
const base = `http://127.0.0.1:${server.port}/demo/`;

// A Linux runner has no GPU, and its headless Chrome then shows a blank canvas
// unless the whole of it (WebGPU and the compositor) runs on SwiftShader.
const gpu = ["--enable-unsafe-webgpu", "--enable-unsafe-swiftshader"];
if (process.platform === "linux") {
  gpu.push("--enable-features=Vulkan", "--use-vulkan=swiftshader", "--use-angle=swiftshader", "--use-webgpu-adapter=swiftshader");
}
const profile = mkdtempSync(join(tmpdir(), "parla-demo-chrome-"));
const proc = Bun.spawn(
  [
    chrome,
    "--headless=new",
    "--hide-scrollbars",
    "--lang=en-US",
    "--accept-lang=en-US",
    "--remote-debugging-port=0",
    "--user-data-dir=" + profile,
    ...(process.env.CHROME_FLAGS?.split(" ") ?? gpu),
    "about:blank",
  ],
  { stdout: "ignore", stderr: "pipe" },
);
const cleanup = () => {
  proc.kill();
  server.stop(true);
  rmSync(profile, { recursive: true, force: true });
};
const give = setTimeout(() => {
  console.error("web-demo-test: timed out");
  cleanup();
  process.exit(1);
}, 600_000);

async function endpoint(): Promise<string> {
  const reader = proc.stderr.getReader();
  let text = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) throw new Error("Chrome exited: " + text);
    text += new TextDecoder().decode(value);
    const m = text.match(/DevTools listening on (ws:\/\/\S+)/);
    if (m) return m[1]!;
  }
}

const ws = new WebSocket(await endpoint());
await new Promise((ok, bad) => ((ws.onopen = ok), (ws.onerror = bad)));
let nextId = 1;
const waiting = new Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }>();
const requests: string[] = [];
const errors: string[] = [];
ws.onmessage = (e) => {
  const m = JSON.parse(String(e.data));
  if (m.id !== undefined) {
    const p = waiting.get(m.id);
    waiting.delete(m.id);
    if (m.error) p?.reject(new Error(m.error.message));
    else p?.resolve(m.result);
  } else if (m.method === "Network.requestWillBeSent") requests.push(m.params.request.url);
  else if (m.method === "Network.webSocketCreated") requests.push(m.params.url);
  else if (m.method === "Log.entryAdded" && m.params.entry.level === "error") errors.push(m.params.entry.text);
};
const send = (method: string, params: object = {}, sessionId?: string) =>
  new Promise<any>((resolve, reject) => {
    const id = nextId++;
    waiting.set(id, { resolve, reject });
    // A frozen page never answers.
    setTimeout(() => {
      if (waiting.delete(id)) reject(new Error(`${method}: no answer in 30 s`));
    }, 30_000);
    ws.send(JSON.stringify({ id, method, params, sessionId }));
  });

let theme: "light" | "dark" = "light";
let sessionId: string | undefined;
const at = (m: string, p: object = {}) => send(m, p, sessionId);
// What a real Parla web app may have kept on this origin.
const kept: Record<string, string> = {
  "parla.web.a11y": "on",
  "parla.web.loader": JSON.stringify({
    background: "#123456",
    text: "#ffffff",
    textMuted: "#dddddd",
    accent: "#ff00ff",
    scheme: "any",
  }),
};

let tab: string | undefined;
/** Opens the page in a new tab of a browser in `theme`; the one before closes. */
async function open() {
  if (tab) await send("Target.closeTarget", { targetId: tab });
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  tab = targetId;
  ({ sessionId } = await send("Target.attachToTarget", { targetId, flatten: true }));
  await at("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await at("Page.enable");
  await at("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: theme }] });
  // GPUI draws and takes keys only in a focused page.
  await at("Emulation.setFocusEmulationEnabled", { enabled: true });
  await at("Network.enable");
  await at("Log.enable");
  await at("Page.addScriptToEvaluateOnNewDocument", {
    source: `for (const [k, v] of Object.entries(${JSON.stringify(kept)})) localStorage.setItem(k, v)`,
  });
  await at("Page.navigate", { url: base });
}

const evaluate = async (expression: string) =>
  (await at("Runtime.evaluate", { expression, returnByValue: true })).result.value;

async function until(what: string, expression: string, ms = 20_000) {
  const deadline = Date.now() + ms;
  for (;;) {
    if (await evaluate(expression)) return;
    if (Date.now() > deadline) {
      await shot("failed");
      const page = await evaluate(
        `"boot=" + !!document.getElementById("boot") + " " + [...document.querySelectorAll("[data-a11y-id]")].map((e) => (e.getAttribute("role") ?? "") + ":" + (e.getAttribute("aria-label") ?? [...e.childNodes].filter((c) => c.nodeType === 3).map((c) => c.textContent).join(""))).join(" / ").slice(0, 3000)`,
      );
      throw new Error(`${what}: not there. ${errors.join(" | ")} ${page}`);
    }
    await Bun.sleep(250);
  }
}

/** Captures until two in a row match: the canvas has stopped changing. */
async function shot(name: string) {
  const deadline = Date.now() + 15_000;
  let data = "";
  for (;;) {
    await Bun.sleep(1000);
    const next: string = (await at("Page.captureScreenshot", { format: "png" })).data;
    if (next === data || Date.now() > deadline) break;
    data = next;
  }
  await Bun.write(join(out, `${name}-${theme}.png`), Buffer.from(data, "base64"));
}

/** The mirror element whose words match `pattern`. */
const found = (pattern: string) =>
  `[...document.querySelectorAll("[data-a11y-id]")].find((e) => new RegExp(${JSON.stringify(pattern)}).test(e.getAttribute("aria-label") ?? e.textContent ?? ""))`;
const present = (pattern: string) => `!!(${found(pattern)})`;
const click = (pattern: string) => evaluate(`(${found(pattern)}).click()`);

/** A real key press, as the keyboard sends it. */
async function key(k: string, code: string, keyCode: number, modifiers = 0) {
  const p = { key: k, code, windowsVirtualKeyCode: keyCode, modifiers };
  await at("Input.dispatchKeyEvent", { type: "keyDown", ...p });
  await at("Input.dispatchKeyEvent", { type: "keyUp", ...p });
}

/** Typed one key at a time, as a person does. */
async function type(text: string) {
  for (const c of text) {
    await at("Input.dispatchKeyEvent", { type: "keyDown", key: c, text: c, unmodifiedText: c });
    await at("Input.dispatchKeyEvent", { type: "keyUp", key: c });
  }
}

async function press(x: number, y: number) {
  const p = { x, y, button: "left", clickCount: 1 };
  await at("Input.dispatchMouseEvent", { type: "mousePressed", ...p });
  await at("Input.dispatchMouseEvent", { type: "mouseReleased", ...p });
}

/** How large the PNG of a part of the page is: a blank part makes a tiny one. */
async function ink(x: number, y: number, width: number, height: number): Promise<number> {
  const clip = { x, y, width, height, scale: 1 };
  return (await at("Page.captureScreenshot", { format: "png", clip })).data.length;
}

/** The mirror does not say what is painted: a blank box makes a tiny PNG. */
async function painted(what: string, x: number, y: number, width: number, height: number, floor: number) {
  const size = await ink(x, y, width, height);
  if (size < floor) {
    await shot("failed");
    throw new Error(`${what} is blank (${size} < ${floor})`);
  }
}

/** A step that fails does not hide the ones after it. */
const failed: string[] = [];
async function step(name: string, run: () => Promise<void>) {
  try {
    await run();
    console.log(`web-demo-test: ok: ${name} (${theme})`);
  } catch (e) {
    failed.push(`${name} (${theme})`);
    console.error(`web-demo-test: FAILED: ${name} (${theme}): ${e instanceof Error ? e.message : e}`);
  }
}

const mac = process.platform === "darwin";
const enter = () => key("Enter", "Enter", 13);
const escape = () => key("Escape", "Escape", 27);
const switcher = () => key("k", "KeyK", 75, mac ? 4 : 2);
/** The switcher's own key hint: nothing else on the page has one. */
const picking = present("^Up arrow Down arrow$");
/** The page's one text input, named after the app's focused field. */
const typing = (name: string) => `document.activeElement?.getAttribute("aria-label") === ${JSON.stringify(name)}`;
const place = (conversation: string) => `location.hash.includes(${JSON.stringify(`/c/${conversation}`)})`;
const lastAuthor = `[...document.querySelectorAll('[data-a11y-id][role="article"]')].at(-1)?.getAttribute("aria-label")`;
/** The results of the search panel, right of the conversation. */
const results = [880, 250, 380, 400] as const;

/** Opens the search and types `query`; the answer is there when it returns. */
async function search(query: string) {
  await click("^Search$");
  await until("the search field", typing("Search messages"));
  await type(query);
  await Bun.sleep(2000);
}

async function visit() {
  await open();
  // The first start compiles the module, slowly on a runner without a GPU.
  await until("the page", `document.getElementById("boot") === null`, 90_000);
  const enable = `[...document.querySelectorAll("button")].find((b) => b.textContent === "Enable accessibility")`;
  await step("a kept choice of a real web app is not read", async () => {
    // "#boot is null" also holds before the new page is parsed, so wait for the
    // button itself. The app adds it before it removes the loader.
    await until(`the "Enable accessibility" button (none if the bridge took the other app's choice)`, `!!${enable}`, 90_000);
    const background = await evaluate(`document.documentElement.style.getPropertyValue("--bg-app")`);
    if (background) throw new Error(`the loader took the colour ${background}`);
  });
  // The accessibility mirror puts the app's words and controls in the DOM.
  await evaluate(`${enable}?.click()`);
  await until("the demo note", present("This is a demo"));
  await step("the conversation and the Download link", async () => {
    await until("the Download link", present("^Download Parla$"));
    await shot("conversation");
    await painted("the composer", 290, 675, 960, 100, 4000);
  });
  await step("a thread", async () => {
    await click("repl(y|ies)");
    await until("the thread", present("^Thread"));
    await shot("thread");
  });
  await step("a search with a hit opens its message", async () => {
    await search("fish chips");
    await shot("search");
    await enter();
    await until("the conversation of the hit", place("C-random"));
  });
  await escape();
  await step("a search without a hit is empty", async () => {
    await search("offline");
    const some = await ink(...results);
    await escape();
    await search("zebra crossing");
    const none = await ink(...results);
    await shot("search-empty");
    if (none * 2 > some) throw new Error(`the empty answer draws as much as a full one (${none}, ${some})`);
  });
  await escape();
  await step("the switcher finds a conversation", async () => {
    await switcher();
    await until("the switcher", picking);
    await shot("switcher");
    await painted("the switcher", 0, 190, 400, 420, 8000);
    await type("mobile");
    await enter();
    await until("the conversation picked", place("C-mobile"));
  });
  await escape();
  await step("a message sent shows in the conversation", async () => {
    // Someone else wrote the last message; the list keeps only the visible ones.
    const before = await evaluate(lastAuthor);
    if (before === "Robin Ellery") throw new Error("the visitor already wrote the last message");
    await press(700, 715);
    await type("The *lighthouse* page is ready :ocean: see `RESERVE`");
    await enter();
    await until("the sent message", `${lastAuthor} === "Robin Ellery"`);
    await shot("sent");
    // Its words are in the conversation: a search from elsewhere leads back.
    await switcher();
    await until("the switcher", picking);
    await type("random");
    await enter();
    await until("another conversation", place("C-random"));
    await search("lighthouse");
    await enter();
    await until("the conversation of the sent message", place("C-mobile"));
  });
  await step("nothing is kept in the browser", async () => {
    const now = await evaluate(`JSON.stringify(Object.fromEntries(Object.entries(localStorage).sort()))`);
    const seeded = JSON.stringify(Object.fromEntries(Object.entries(kept).sort()));
    if (now !== seeded) throw new Error(`localStorage changed: ${now}`);
  });
}

try {
  for (theme of ["light", "dark"] as const) await visit();
  const foreign = foreignRequests(requests, base);
  if (foreign.length > 0) throw new Error(`requests for other files: ${foreign.join(", ")}`);
  // What a first visit downloads; Pages compresses with gzip.
  const files = new Set(requests.filter((u) => u.startsWith(base)).map((u) => distPath(new URL(u).pathname.replace(/^\/demo/, "/app"))!));
  let raw = 0;
  let gzip = 0;
  for (const f of files) {
    const bytes = await Bun.file(join(dist, f)).bytes();
    raw += bytes.length;
    gzip += Bun.gzipSync(bytes).length;
  }
  console.log(`web-demo-test: download ${files.size} files, ${raw} bytes, ${gzip} bytes gzip`);
  if (failed.length > 0) throw new Error(`${failed.length} failed: ${failed.join("; ")}`);
  console.log(`web-demo-test: ok (${requests.length} requests, all for the page's own files)`);
} finally {
  clearTimeout(give);
  cleanup();
}
process.exit(0);
