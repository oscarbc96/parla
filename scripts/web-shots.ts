// Headless screenshots of the browser app (apps/web/dist, from `mise run
// web:build`): the sign-in screen in light and dark, and the page a browser
// without WebGPU and WebGL shows. Written to target/web-shots/. Needs Chrome
// (CHROME=<path> overrides the macOS default). No account: the page is served
// as static files, so only the first-run screens render.
import { mkdirSync, existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dir, "..");
const dist = join(root, "apps/web/dist");
const out = join(root, "target/web-shots");
const chrome = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
if (!existsSync(join(dist, "index.html"))) throw new Error("run `mise run web:build` first");
if (!existsSync(chrome)) throw new Error(`Chrome not found at ${chrome}; set CHROME`);
mkdirSync(out, { recursive: true });

const types: Record<string, string> = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".css": "text/css",
  ".wasm": "application/wasm",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
};
const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(req) {
    // The server serves the app at /app/; here the files are at the root.
    const path = new URL(req.url).pathname.replace(/^\/app(?=\/)/, "");
    if (path === "/") {
      // The server fills the page's base the way it would behind this address.
      const base = `http://127.0.0.1:${server.port}/app/`;
      const html = readFileSync(join(dist, "index.html"), "utf8").replaceAll("@BASE@", base).replaceAll("@PATH@", "/app/");
      return new Response(html, { headers: { "content-type": "text/html; charset=utf-8" } });
    }
    const file = Bun.file(join(dist, path));
    const ext = file.name?.slice(file.name.lastIndexOf(".")) ?? "";
    return new Response(file, { headers: { "content-type": types[ext] ?? "application/octet-stream" } });
  },
});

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
    "--window-size=1280,800",
    "about:blank",
  ],
  { stdout: "ignore", stderr: "pipe" },
);
const endpoint = await (async () => {
  const reader = proc.stderr.getReader();
  let text = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) throw new Error("Chrome exited: " + text);
    text += new TextDecoder().decode(value);
    const m = text.match(/DevTools listening on (ws:\/\/\S+)/);
    if (m) return m[1];
  }
})();
const browser = new WebSocket(endpoint);
await new Promise((r) => (browser.onopen = r));
let nextId = 1;
const waiting = new Map<number, (v: any) => void>();
browser.onmessage = (e) => {
  const m = JSON.parse(String(e.data));
  waiting.get(m.id)?.(m);
};
const send = (method: string, params: object = {}, sessionId?: string) =>
  new Promise<any>((resolve, reject) => {
    const id = nextId++;
    waiting.set(id, (m) => (m.error ? reject(new Error(`${method}: ${m.error.message}`)) : resolve(m.result)));
    browser.send(JSON.stringify({ id, method, params, sessionId }));
  });

async function shot(name: string, scheme: "light" | "dark", supported: boolean) {
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  const at = (m: string, p: object = {}) => send(m, p, sessionId);
  await at("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await at("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
  await at("Emulation.setLocaleOverride", { locale: "en-US" });
  await at("Emulation.setUserAgentOverride", { userAgent: "Chrome", acceptLanguage: "en-US" });
  await at("Page.enable");
  if (!supported) {
    await at("Page.addScriptToEvaluateOnNewDocument", {
      source: `delete Navigator.prototype.gpu;
        Object.defineProperty(navigator, "gpu", { value: undefined, configurable: true });
        HTMLCanvasElement.prototype.getContext = () => null;`,
    });
  }
  await at("Page.navigate", { url: `http://127.0.0.1:${server.port}/` });
  // The app draws after the wasm and the fonts load: poll the page, not the app.
  const deadline = Date.now() + (supported ? 60_000 : 8_000);
  for (;;) {
    const r = await at("Runtime.evaluate", {
      expression: supported
        ? `document.getElementById("boot") === null`
        : `(document.getElementById("boot")?.dataset.state ?? "") === "unsupported"`,
    });
    if (r.result.value === true) break;
    if (Date.now() > deadline) {
      const now = await at("Runtime.evaluate", { expression: `String(navigator.gpu) + " | " + document.body.innerHTML.slice(0, 300)` });
      throw new Error(`${name}: the page did not settle: ${JSON.stringify(now.result.value)}`);
    }
    await Bun.sleep(250);
  }
  await Bun.sleep(1000);
  const { data } = await at("Page.captureScreenshot", { format: "png" });
  await Bun.write(join(out, `${name}.png`), Buffer.from(data, "base64"));
  await send("Target.closeTarget", { targetId });
  console.log(`web-shots: ${name}.png`);
}

try {
  await shot("sign-in-light", "light", true);
  await shot("sign-in-dark", "dark", true);
  await shot("unsupported-dark", "dark", false);
  await shot("unsupported-light", "light", false);
} finally {
  browser.close();
  proc.kill();
  server.stop();
}
