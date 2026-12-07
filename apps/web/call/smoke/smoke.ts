// Smoke test of the call guest route (S 8.6.7) in headless Chrome, outside
// the default gates: `mise run server:guest-page-smoke`. The shell wrapper
// (scripts/server/guest-page-smoke.sh) starts a server with the relay and the
// browser app embedded (`--features web-client`): the guests open
// `/call/<code>`, which the server serves from the app build's call module
// (apps/web/dist/call). Chrome is the system's (CHROME, nothing downloaded).
// The run fails on any policy violation of a page or worker. The member alice (dev token) is a real MLS device: the
// helper `smoke_member` (server/examples/smoke_member.rs, on call_crypto, path in
// SMOKE_MEMBER_BIN) starts an end-to-end encrypted call, creates its group,
// makes the guest link and commits the guests' key packages (design doc
// 2026-11-27-call-e2ee-design.md). This script admits and drives the guests:
//
// - Ana and Ben join, are admitted, get their keys ("End-to-end encrypted"),
//   turn on camera and microphone (Chromium's fake devices) and must each see
//   the other's video drawn (non-blank pixels in the remote tile) and hear the
//   other's audio (the level the NetEq worker plays), all of it encrypted;
// - the member decrypts both guests' audio and video, and all three show the
//   same safety code (Verify);
// - the member sends a plain audio packet (the relay drops it) and a sealed one
//   with a bit flipped (forwarded, refused by each guest);
// - Cat joins and is denied: "Nobody let you in";
// - Ana leaves: "You left the call"; the member removes her leaf and Ben moves
//   to the new epoch with the member's new code; alice leaves, the call ends
//   for Ben: "The call has ended".
//
// SMOKE_INTEROP=1 (design doc 11.3; no mise task runs it: the example
// `interop_member` it needs does not exist, so `server:guest-page-interop` was
// removed): the member would be the real desktop engine instead, `interop_member` (an example of
// the native provider crate: the native provider and the calls crate's
// RelayCall with its MLS driver, a 440 Hz tone and the synthetic camera). It admits Ana and Ben itself and denies Cat; the
// guests must also hear and see the desktop, the desktop must decode both
// guests' audio and video, and the probe comes from a second person (bob) on a
// raw relay connection.
//
// Usage: bun smoke.ts <base-url> <out-dir>

import { chromium, type Page, type Worker } from "playwright";

const [base, out = "out"] = process.argv.slice(2);
if (!base) throw new Error("usage: bun smoke.ts <base-url> [out-dir]");
const TOKEN = "tok1";
const auth = { Authorization: `Bearer ${TOKEN}` };
const t0 = Date.now();
const log = (...a: unknown[]) => console.log(`[${((Date.now() - t0) / 1000).toFixed(1)}s]`, ...a);
const failures: string[] = [];
/// SMOKE_VERBOSE=1 logs every console line of the pages and their workers.
const verbose = process.env.SMOKE_VERBOSE === "1";
const check = (ok: boolean, what: string) => {
  log(ok ? "ok  " : "FAIL", what);
  if (!ok) failures.push(what);
};

async function api(method: string, path: string, body?: unknown) {
  const r = await fetch(`${base}${path}`, {
    method,
    headers: { ...auth, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await r.text();
  if (r.status >= 300) throw new Error(`${method} ${path}: ${r.status} ${text}`);
  return text ? JSON.parse(text) : null;
}

// ------------------------------------------------------------- the call
// The member device: one JSON line per event on its stdout, commands on stdin.
const memberBin = process.env.SMOKE_MEMBER_BIN;
if (!memberBin) throw new Error("SMOKE_MEMBER_BIN is not set (the smoke_member helper)");
type MemberEvent = Record<string, unknown> & { event: string };
const memberEvents: MemberEvent[] = [];
/// PARLA_SMOKE_PLAIN=1: the same call without end-to-end encryption, the
/// baseline of the processor numbers; the encryption checks are skipped.
const plain = process.env.PARLA_SMOKE_PLAIN === "1";
/// SMOKE_INTEROP=1: the member is the desktop engine (`interop_member`).
const interop = process.env.SMOKE_INTEROP === "1";
if (interop && plain) throw new Error("SMOKE_INTEROP and PARLA_SMOKE_PLAIN do not go together");
const memberArgs = interop ? ["--admit", "Ana,Ben", "--tap-token", "tok2"] : plain ? ["--plain"] : [];
const member = Bun.spawn([memberBin, base, TOKEN, ...memberArgs], { stdin: "pipe", stdout: "pipe", stderr: "inherit" });
(async () => {
  const dec = new TextDecoder();
  let buf = "";
  for await (const chunk of member.stdout) {
    buf += dec.decode(chunk);
    let i;
    while ((i = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, i);
      buf = buf.slice(i + 1);
      try {
        const ev = JSON.parse(line) as MemberEvent;
        memberEvents.push(ev);
        if (verbose || ev.event !== "stats") log("member", line.slice(0, 300));
      } catch {
        log("member (not json)", line);
      }
    }
  }
})();
function tell(cmd: string) {
  member.stdin.write(`${cmd}\n`);
  member.stdin.flush();
}
async function memberEvent(kind: string, after = 0, ms = 20_000): Promise<MemberEvent> {
  const end = Date.now() + ms;
  for (;;) {
    const ev = memberEvents.slice(after).find((e) => e.event === kind);
    if (ev) return ev;
    const err = memberEvents.find((e) => e.event === "error");
    if (err) throw new Error(`member: ${String(err.error)}`);
    if (Date.now() > end) throw new Error(`member: no ${kind} event`);
    await Bun.sleep(100);
  }
}
/// The member's latest safety code.
const memberCode = () => String(memberEvents.filter((e) => e.event === "epoch").at(-1)?.safety ?? "");

const ready = await memberEvent("ready", 0, 60_000);
const W = String(ready.workspace);
const CALL = String(ready.call);
const link = { url: String(ready.link) };
log("call", CALL, "link", link.url);

// Waiting guests arrive as `call_guest_waiting` events on alice's socket.
const waiting = new Map<string, string>(); // display name -> guest id
const events = new WebSocket(`${base.replace(/^http/, "ws")}/v1/workspaces/${W}/events?after=0`, {
  headers: auth,
} as unknown as string[]);
function findWaiting(v: unknown): void {
  if (!v || typeof v !== "object") return;
  const o = v as Record<string, unknown>;
  if (o.type === "call_guest_waiting" && typeof o.guest === "string" && o.call === CALL) {
    waiting.set(String(o.display_name), o.guest);
  }
  for (const x of Object.values(o)) findWaiting(x);
}
events.onmessage = (e) => {
  try {
    findWaiting(JSON.parse(String(e.data)));
  } catch {}
};

async function guestId(name: string): Promise<string> {
  for (let i = 0; i < 100; i++) {
    const g = waiting.get(name);
    if (g) return g;
    await Bun.sleep(100);
  }
  throw new Error(`no call_guest_waiting for ${name}`);
}

// ------------------------------------------------------------ the guests
const chrome = process.env.CHROME;
if (!chrome) throw new Error("CHROME is not set (the system Chrome; the wrapper sets it)");
const browser = await chromium.launch({
  executablePath: chrome,
  args: [
    "--use-fake-device-for-media-stream",
    "--use-fake-ui-for-media-stream",
    "--autoplay-policy=no-user-gesture-required",
  ],
});

/// Every content security policy violation a page or worker reported.
const violations: string[] = [];
function watch(name: string, page: Page) {
  const keep = (kind: string, text: string) => {
    if (/Content Security Policy|violates the following|Refused to/i.test(text)) {
      violations.push(`${name} ${kind}: ${text.slice(0, 300)}`);
    }
    if (verbose || /error|refused|violat|failed|panicked/i.test(text)) log(name, kind, text.slice(0, 400));
  };
  page.on("console", (m) => keep(`console.${m.type()}`, m.text()));
  page.on("pageerror", (e) => keep("pageerror", String(e)));
  page.on("response", (r) => {
    if (r.status() >= 400) log(name, `HTTP ${r.status()}`, r.url());
  });
  page.on("worker", (w: Worker) => {
    w.on("console", (m) => keep(`worker(${w.url().split("/").pop()}).${m.type()}`, m.text()));
  });
}

/// Waits until `#id`'s text satisfies `ok`. Polled from here: Playwright's
/// waitForFunction evaluates a string in the page, which its policy refuses
/// (and should).
async function textUntil(page: Page, sel: string, ok: (t: string) => boolean, ms: number) {
  const end = Date.now() + ms;
  for (;;) {
    const t = (await page.textContent(sel)) ?? "";
    if (ok(t)) return t;
    if (Date.now() > end) throw new Error(`${sel} stayed "${t}"`);
    await page.waitForTimeout(200);
  }
}

/// `checkDevices`: press "Check microphone and camera" first (Ben does not, so the
/// devices are found only in the call).
async function guest(name: string, checkDevices = true): Promise<Page> {
  const ctx = await browser.newContext({
    permissions: ["camera", "microphone"],
    // The page speaks the browser's language (en, es, ca); the checks read English.
    locale: "en-US",
  });
  const page = await ctx.newPage();
  watch(name, page);
  {
    // Counts what the page sends to and hears from its workers, by kind, and
    // keeps the loudest level the NetEq worker reports while it plays the
    // remote audio (each page has one remote peer, so one NetEq worker).
    await page.addInitScript(() => {
      const w = window as unknown as { __wk: Record<string, number> };
      w.__wk = {};
      // Nothing may create a MediaStreamTrackGenerator: the page ships no
      // polyfill for browsers without one (Safari, Firefox).
      (window as unknown as Record<string, unknown>).MediaStreamTrackGenerator = class {
        constructor() {
          w.__wk.generator = (w.__wk.generator ?? 0) + 1;
          throw new Error("MediaStreamTrackGenerator used");
        }
      };
      const bump = (k: string) => (w.__wk[k] = (w.__wk[k] ?? 0) + 1);
      let workers = 0;
      const post = Worker.prototype.postMessage;
      Worker.prototype.postMessage = function (this: Worker, m: unknown, ...rest: unknown[]) {
        const o = m as Record<string, unknown> | null;
        bump(`to:${(o && (o.cmd ?? o.type ?? o.kind)) ?? typeof m}`);
        return (post as (...a: unknown[]) => void).call(this, m, ...rest);
      };
      const add = Worker.prototype.addEventListener;
      const Orig = window.Worker;
      window.Worker = class extends Orig {
        constructor(u: string | URL, o?: WorkerOptions) {
          super(u, o);
          const n = workers++;
          add.call(this, "message", (e: Event) => {
            const d = (e as MessageEvent).data as Record<string, unknown> | null;
            if (d && d.type === "audioLevel" && typeof d.rms === "number") {
              w.__wk.maxRms = Math.max(w.__wk.maxRms ?? 0, d.rms);
              // Per worker: a NetEq worker plays one remote peer.
              w.__wk[`rms:${n}`] = Math.max(w.__wk[`rms:${n}`] ?? 0, d.rms);
            }
            bump(`from:${String(u).split("/").pop()?.slice(0, 12)}:${(d && (d.type ?? d.cmd)) ?? typeof d}`);
          });
        }
      } as typeof Worker;
    });
  }
  const response = await page.goto(verbose ? `${link.url}?debug` : link.url);
  // The page comes from the app build (its call module), with the policy that
  // names no `blob:` script.
  const policy = response?.headers()["content-security-policy"] ?? "";
  const scripts = policy.split(";").map((d) => d.trim()).find((d) => d.startsWith("script-src ")) ?? "";
  check(scripts === "script-src 'self' 'wasm-unsafe-eval'", `${name}: script-src is "${scripts}"`);
  check(
    (await page.locator("link#pcm-worklet").getAttribute("href"))?.startsWith("assets/pcm_player_worklet-") === true,
    `${name}: the page names the PCM worklet file (the app's call module)`,
  );
  await page.waitForSelector("#s-setup:not([hidden]), #s-unsupported:not([hidden])", { timeout: 30_000 });
  check(await page.isVisible("#s-setup"), `${name}: the join form shows (supported browser)`);
  if (checkDevices) {
    await page.click("#check");
    await textUntil(page, "#devices-msg", (t) => t !== "", 10_000);
  }
  await page.fill("#name", name);
  await page.click("#join");
  // Waiting; or already denied (the interop member answers at once).
  await page.waitForSelector("#s-wait:not([hidden]), #s-done:not([hidden])", { timeout: 20_000 });
  return page;
}

/// Turns a toggle on if it is off (the device check already turns both on).
async function ensureOn(page: Page, id: string) {
  if ((await page.getAttribute(id, "aria-pressed")) !== "true") await page.click(id);
}

/// Non-blank pixels in a remote video canvas, read back in the page: the
/// first remote tile, or with `caption` the tile with that caption (`null`: the
/// first one whose caption does not end in "(guest)", the desktop member).
async function remoteVideo(page: Page, caption?: string | null) {
  return page.evaluate((caption) => {
    const figs = [...document.querySelectorAll<HTMLElement>("#tiles figure:not(.self)")];
    const fig =
      caption === undefined
        ? figs[0]
        : figs.find((f) => {
            const t = f.querySelector("figcaption")?.textContent ?? "";
            return caption === null ? t !== "" && !t.endsWith("(guest)") : t === caption;
          });
    const c = fig?.querySelector<HTMLCanvasElement>("canvas[id^='v-']");
    if (!c || !c.width || !c.height) return { lit: 0, w: c?.width ?? 0, h: c?.height ?? 0 };
    const t = document.createElement("canvas");
    t.width = 64;
    t.height = 36;
    const g = t.getContext("2d")!;
    g.drawImage(c, 0, 0, t.width, t.height);
    const d = g.getImageData(0, 0, t.width, t.height).data;
    let lit = 0;
    for (let i = 0; i < d.length; i += 4) if (d[i] + d[i + 1] + d[i + 2] > 30) lit++;
    return { lit: lit / (t.width * t.height), w: c.width, h: c.height };
  }, caption);
}

/// The remote peers whose audio the page played (one NetEq worker each) at
/// an RMS of at least `min`.
async function peersHeard(page: Page, min: number) {
  return page.evaluate(
    (min) =>
      Object.entries((window as unknown as { __wk: Record<string, number> }).__wk).filter(
        ([k, v]) => k.startsWith("rms:") && v >= min,
      ).length,
    min,
  );
}

/// The remote tiles' captions.
async function captions(page: Page) {
  return page.$$eval("#tiles figure:not(.self) figcaption", (cs) => cs.map((c) => c.textContent ?? ""));
}

/// The loudest remote audio the page's NetEq worker has played (RMS, 0 to 1).
async function remoteLevel(page: Page) {
  return page.evaluate(() => Number((window as unknown as { __wk: { maxRms?: number } }).__wk.maxRms ?? 0));
}

let code = 0;
try {
  const ana = await guest("Ana");
  const ben = await guest("Ben", false);
  for (const n of ["Ana", "Ben"]) {
    if (interop) {
      // The desktop member admits them (it watches its own event socket).
      const g = await guestId(n);
      const end = Date.now() + 20_000;
      while (!memberEvents.some((e) => e.event === "admitted" && e.guest === g) && Date.now() < end) {
        await Bun.sleep(100);
      }
      check(memberEvents.some((e) => e.event === "admitted" && e.guest === g), `desktop: admitted ${n}`);
    } else {
      await api("POST", `/v1/workspaces/${W}/calls/${CALL}/guests/${await guestId(n)}/admit`);
    }
  }
  for (const [n, p] of [["Ana", ana], ["Ben", ben]] as const) {
    await textUntil(p, "#call-status", (t) => t === "In the call", 30_000);
    check(true, `${n}: in the call`);
    if (plain) {
      await textUntil(p, "#e2ee-mark", (t) => t === "Not end-to-end encrypted", 10_000);
      check(true, `${n}: the call is marked as not end-to-end encrypted`);
    } else {
      await textUntil(p, "#e2ee-mark", (t) => t === "End-to-end encrypted", 30_000);
      check((await p.getAttribute("#e2ee-mark", "data-state")) === "on", `${n}: the call is end-to-end encrypted`);
    }
    await ensureOn(p, "#mic");
    await ensureOn(p, "#cam");
  }
  // Video and audio need a keyframe and a few seconds of audio.
  for (const [n, p, other] of [["Ana", ana, "Ben"], ["Ben", ben, "Ana"]] as const) {
    let v = { lit: 0, w: 0, h: 0 };
    let level = 0;
    for (let i = 0; i < 40 && (v.lit < 0.5 || level < 0.01); i++) {
      await p.waitForTimeout(500);
      v = await remoteVideo(p, interop ? `${other} (guest)` : undefined);
      level = Math.max(level, await remoteLevel(p));
    }
    const label = interop
      ? ((await captions(p)).find((c) => c === `${other} (guest)`) ?? null)
      : await p.textContent("#tiles figure:not(.self) figcaption");
    const people = await p.$$eval("#people-call li", (ls) => ls.map((l) => l.textContent));
    log(n, JSON.stringify({ video: v, level, label, people }));
    if (verbose) log(n, "worker messages", JSON.stringify(await p.evaluate(() => (window as unknown as { __wk: unknown }).__wk)));
    check(label === `${other} (guest)`, `${n}: the remote tile is labelled "${other} (guest)"`);
    check(v.lit >= 0.5, `${n}: ${other}'s video is drawn (${(v.lit * 100).toFixed(0)}% lit, ${v.w}x${v.h})`);
    check(level >= 0.01, `${n}: ${other}'s audio is decoded and played (RMS ${level.toFixed(3)})`);
    check(people.includes(`${other} (guest)`), `${n}: the people list has ${other}`);
    if (interop) {
      // The desktop: its tone on a second NetEq worker, and (with video in
      // its build) its synthetic camera drawn in its tile.
      let heard = 0;
      let dv = { lit: 0, w: 0, h: 0 };
      for (let i = 0; i < 40 && (heard < 2 || (ready.video && dv.lit < 0.5)); i++) {
        heard = await peersHeard(p, 0.01);
        dv = await remoteVideo(p, null);
        if (heard < 2 || (ready.video && dv.lit < 0.5)) await p.waitForTimeout(500);
      }
      const caps = await captions(p);
      log(n, "desktop", JSON.stringify({ heard, video: dv, caps }));
      check(caps.some((c) => c !== "" && !c.endsWith("(guest)")), `${n}: a tile for the desktop member (${caps.join(", ")})`);
      check(heard >= 2, `${n}: hears both the desktop and ${other} (${heard} remote peers played)`);
      if (ready.video) {
        check(dv.lit >= 0.5, `${n}: the desktop's video is drawn (${(dv.lit * 100).toFixed(0)}% lit, ${dv.w}x${dv.h})`);
      }
    }
    await p.screenshot({ path: `${out}/${n}.png` });
  }

  // Processor time of each page's main thread (where frames are sealed and
  // opened) over ten seconds of the two-way call, from Chromium's metrics.
  for (const [n, p] of [["Ana", ana], ["Ben", ben]] as const) {
    const cdp = await p.context().newCDPSession(p);
    await cdp.send("Performance.enable");
    const m = async () =>
      Object.fromEntries(
        ((await cdp.send("Performance.getMetrics")).metrics as { name: string; value: number }[]).map((x) => [
          x.name,
          x.value,
        ]),
      );
    const a = await m();
    await p.waitForTimeout(10_000);
    const b = await m();
    const wall = b.Timestamp - a.Timestamp;
    const pct = (k: string) => ((100 * (b[k] - a[k])) / wall).toFixed(1);
    log(
      n,
      `cpu ${plain ? "plain" : "encrypted"}: task ${pct("TaskDuration")}%, script ${pct("ScriptDuration")}% of one core over ${wall.toFixed(1)} s`,
    );
  }

  if (!plain) {
  // The member decrypts what each guest sends: it holds the same keys.
  const guests = { Ana: `guest:${await guestId("Ana")}`, Ben: `guest:${await guestId("Ben")}` };
  const before = memberEvents.length;
  tell("stats");
  const stats = (await memberEvent("stats", before)).senders as Record<
    string,
    Record<string, { opened: number; refused: number }>
  >;
  for (const [n, id] of Object.entries(guests)) {
    const s = stats[id] ?? {};
    log(n, "at the member", JSON.stringify(s));
    check((s.audio?.opened ?? 0) > 0, `member: decrypts ${n}'s audio (${s.audio?.opened ?? 0} frames)`);
    check((s.video?.opened ?? 0) > 0, `member: decrypts ${n}'s video (${s.video?.opened ?? 0} frames)`);
    const refused = Object.values(s).reduce((a, k) => a + k.refused, 0);
    check(refused === 0, `member: none of ${n}'s frames was refused (${refused})`);
  }
  let memberRefused = 0;
  if (interop) {
    const ev = (await memberEvent("stats", before)) as MemberEvent & {
      video: Record<string, { frames: number; width: number; height: number }>;
      level: number;
      totals: { refused: number };
    };
    for (const [n, id] of Object.entries(guests)) {
      const f = ev.video[id]?.frames ?? 0;
      check(f > 0, `desktop: decodes ${n}'s camera (${f} frames, ${ev.video[id]?.width}x${ev.video[id]?.height})`);
    }
    check(ev.level >= 0.01, `desktop: plays the guests' audio (loudest RMS ${ev.level.toFixed(3)})`);
    memberRefused = ev.totals.refused;
    check(memberRefused === 0, `desktop: no frame refused at all (${memberRefused})`);
  }

  // Everyone shows the same safety code (D 7.4), behind "Verify".
  for (const [n, p] of [["Ana", ana], ["Ben", ben]] as const) {
    await p.click("#verify");
    const code = await textUntil(p, "#safety-digits", (t) => t !== "" && t === memberCode(), 10_000).catch(
      async () => (await p.textContent("#safety-digits")) ?? "",
    );
    check(code === memberCode(), `${n}: the safety code matches the member's (${code} / ${memberCode()})`);
    const fp = (await p.textContent("#fingerprint")) ?? "";
    check(/^[0-9a-f]{4}( [0-9a-f]{4}){4}$/.test(fp), `${n}: shows its key's fingerprint (${fp})`);
    await p.screenshot({ path: `${out}/${n}-verify.png` });
  }

  // The relay drops plain media; a forged frame it forwards, and each guest refuses it.
  const refusedOf = async (p: Page) => Number((await p.getAttribute("#e2ee-mark", "data-refused")) ?? "NaN");
  const r0 = [await refusedOf(ana), await refusedOf(ben)];
  check(r0[0] === 0 && r0[1] === 0, `guests: no frame refused before the probe (${JSON.stringify(r0)})`);
  const probeAt = memberEvents.length;
  tell("probe");
  await memberEvent("probe", probeAt);
  await ana.waitForTimeout(2_500);
  const r1 = [await refusedOf(ana), await refusedOf(ben)];
  log("refused before/after the probe", JSON.stringify({ r0, r1 }));
  if (interop) {
    const after = memberEvents.length;
    tell("stats");
    const st = await memberEvent("stats", after);
    const t = st.totals as { refused: number };
    // Everything the desktop received from the tap, by kind: the forged frame
    // refused, and nothing else (held, dropped or opened) arrived.
    const tap = String((memberEvents.slice(probeAt).find((e) => e.event === "probe") ?? {}).tap ?? "");
    const fromTap = Object.values(
      ((st.senders as Record<string, Record<string, Record<string, number>>>)[tap] ?? {}) as Record<
        string,
        Record<string, number>
      >,
    ).reduce(
      (a, k) => ({
        refused: a.refused + (k.refused ?? 0),
        other: a.other + (k.opened ?? 0) + (k.held ?? 0) + (k.dropped ?? 0),
      }),
      { refused: 0, other: 0 },
    );
    check(
      tap !== "" && t.refused - memberRefused === 1 && fromTap.refused === 1 && fromTap.other === 0,
      `desktop: the bit-flipped frame is refused, the plain one never arrives (refused ${memberRefused} to ${t.refused}; from the tap ${JSON.stringify(fromTap)})`,
    );
  }
  check(
    r1[0] - r0[0] === 1 && r1[1] - r0[1] === 1,
    "guests: the bit-flipped frame is refused, the plain one never arrives (dropped by the relay)",
  );
  }

  for (const [n, p] of [["Ana", ana], ["Ben", ben]] as const) {
    const g = await p.evaluate(() => (window as unknown as { __wk: { generator?: number } }).__wk.generator ?? 0);
    check(g === 0, `${n}: MediaStreamTrackGenerator never constructed (${g})`);
  }
  const cat = await guest("Cat");
  if (!interop) await api("POST", `/v1/workspaces/${W}/calls/${CALL}/guests/${await guestId("Cat")}/deny`);
  await cat.waitForSelector("#s-done:not([hidden])", { timeout: 15_000 });
  check((await cat.textContent("#done-msg"))?.startsWith("Nobody let you in") ?? false, "Cat: denied");

  const codeWithAna = memberCode();
  const epochsBefore = memberEvents.filter((e) => e.event === "epoch").length;
  await ana.click("#leave");
  await ana.waitForSelector("#s-done:not([hidden])", { timeout: 10_000 });
  check((await ana.textContent("#done-msg")) === "You left the call.", "Ana: left");
  // Her leaf goes (a new epoch); Ben follows the member there.
  if (!plain) {
  const end = Date.now() + 40_000;
  while (memberEvents.filter((e) => e.event === "epoch").length === epochsBefore && Date.now() < end) {
    await Bun.sleep(200);
  }
  check(memberCode() !== codeWithAna, "member: a new epoch once Ana left");
  const benCode = await textUntil(ben, "#safety-digits", (t) => t === memberCode(), 10_000).catch(
    async () => (await ben.textContent("#safety-digits")) ?? "",
  );
  check(benCode === memberCode() && benCode !== codeWithAna, `Ben: moved to the new epoch's code (${benCode})`);
  }

  tell("leave");
  await memberEvent("left");
  await ben.waitForSelector("#s-done:not([hidden])", { timeout: 20_000 });
  check((await ben.textContent("#done-msg")) === "The call has ended.", "Ben: the call ended");
} catch (e) {
  failures.push(String(e));
  log("FAIL", String(e));
} finally {
  events.close();
  member.kill();
  await browser.close();
}
check(violations.length === 0, `no policy violation in the pages or workers${violations.length ? ": " + violations.join(" | ") : ""}`);
if (failures.length) {
  console.log(`\nguest page smoke: ${failures.length} failed`);
  code = 1;
} else {
  console.log("\nguest page smoke: all passed");
}
process.exit(code);
