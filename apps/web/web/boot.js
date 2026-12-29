// The loader: no inline script, the server's policy allows only its own files.
// It sets the colour scheme, checks the browser can draw the app, keeps the
// OAuth answer for the app, then loads the WebAssembly module.

const text = {
  en: {
    loading: "Loading Parla",
    unsupported:
      "This browser cannot run Parla. It needs WebGPU or WebGL 2: use a current version of Chrome, Edge, Firefox or Safari.",
    failed: "Parla could not start. Reload the page, or try another browser.",
    insecure:
      "Parla needs a secure connection. Open this server over https (plain http only works on this computer).",
  },
  es: {
    loading: "Cargando Parla",
    unsupported:
      "Este navegador no puede ejecutar Parla. Necesita WebGPU o WebGL 2: usa una versión actual de Chrome, Edge, Firefox o Safari.",
    failed: "Parla no pudo arrancar. Recarga la página o prueba con otro navegador.",
    insecure:
      "Parla necesita una conexión segura. Abre este servidor con https (http solo funciona en este ordenador).",
  },
  ca: {
    loading: "Carregant Parla",
    unsupported:
      "Aquest navegador no pot executar Parla. Necessita WebGPU o WebGL 2: fes servir una versió actual de Chrome, Edge, Firefox o Safari.",
    failed: "Parla no ha pogut arrencar. Recarrega la pàgina o prova amb un altre navegador.",
    insecure:
      "Parla necessita una connexió segura. Obre aquest servidor amb https (http només funciona en aquest ordinador).",
  },
};

// The colours of the last theme, which the app keeps (src/loader_colors.rs).
// They go into CSS, so only hex colours pass; anything else keeps the built-in theme.
// Following the system, they count only for the scheme they were saved under.
function loaderColors(raw, scheme) {
  try {
    const { background, text, textMuted, accent, scheme: saved } = JSON.parse(raw);
    const hex = /^#[0-9a-f]{6}([0-9a-f]{2})?$/i;
    if (![background, text, textMuted, accent].every((c) => typeof c === "string" && hex.test(c))) return null;
    if (saved !== "any" && saved !== scheme) return null;
    return { "--bg-app": background, "--text": text, "--text-muted": textMuted, "--accent": accent };
  } catch {
    return null;
  }
}

const lang = (navigator.language || "en").slice(0, 2).toLowerCase();
const words = text[lang] || text.en;
document.documentElement.lang = text[lang] ? lang : "en";

const boot = document.getElementById("boot");
const label = document.getElementById("boot-text");
const setState = (state, message) => {
  boot.dataset.state = state;
  label.textContent = message;
};
setState("loading", words.loading);

const meta = (name) => document.querySelector(`meta[name="${name}"]`)?.content ?? "";

let saved = null;
try {
  // The demo reads nothing a real app on this address kept.
  if (meta("parla-mode") !== "demo") saved = localStorage.getItem("parla.web.loader");
} catch {
  // Storage blocked: the built-in theme.
}

// The theme follows the browser (an event, not a timer).
const dark = matchMedia("(prefers-color-scheme: dark)");
const applyTheme = () => {
  const root = document.documentElement;
  const scheme = dark.matches ? "dark" : "light";
  root.dataset.theme = scheme;
  const colours = loaderColors(saved, scheme);
  for (const name of ["--bg-app", "--text", "--text-muted", "--accent"]) {
    if (colours) root.style.setProperty(name, colours[name]);
    else root.style.removeProperty(name);
  }
};
applyTheme();
dark.addEventListener("change", applyTheme);

// The app reports a failure after the module loaded (no window, bad config).
addEventListener("parla-failed", () => setState("failed", words.failed));

function canDraw() {
  if (navigator.gpu) return true;
  try {
    const gl = document.createElement("canvas").getContext("webgl2");
    // The probe must not keep a GPU context alive.
    gl?.getExtension("WEBGL_lose_context")?.loseContext();
    return !!gl;
  } catch {
    return false;
  }
}

// The guest page loads its own module, never this one.
if (meta("parla-mode") === "guest") {
  boot.remove();
} else if (!isSecureContext) {
  // Plain http off this computer: no WebGPU, no storage worth trusting.
  setState("insecure", words.insecure);
} else if (!canDraw() || typeof WebAssembly !== "object") {
  setState("unsupported", words.unsupported);
} else {
  // The server says where the app is served (its public address, with any
  // path prefix of a reverse proxy). The sign-in redirect lands on
  // <base>callback/?code=...: keep the answer for the app and show the plain
  // address.
  const base = new URL(meta("parla-base"), location.href);
  if (location.pathname.replace(/\/$/, "") === new URL("callback", base).pathname) {
    try {
      sessionStorage.setItem("parla-callback", location.search);
    } catch {
      // Private mode without storage: the app asks the user to sign in again.
    }
    history.replaceState(null, "", base.pathname);
  }
  // The call module: a separate, larger wasm, fetched on the first call only (the app
  // asks for it through `parlaCall.load()`; nothing loads it, or preloads it, before).
  let loading;
  const loadCall = () =>
    (loading ??= (async () => {
      const js = meta("parla-call-js");
      if (!js || js.includes("@")) throw new Error("this page names no call module");
      // The module reads two worker addresses from <link id="..."> elements of its
      // page and starts the capture polyfill from a <script id="track-processor">
      // (the call page has them in its markup; the app's page gets them here).
      const put = (tag, id, attr, name) => {
        if (document.getElementById(id)) return;
        const el = document.createElement(tag);
        el.id = id;
        el.setAttribute(attr, new URL(meta(name), document.baseURI).href);
        document.head.append(el);
      };
      put("link", "neteq-worker", "href", "parla-call-neteq-worker");
      put("link", "codecs-worker", "href", "parla-call-codecs-worker");
      put("link", "pcm-worklet", "href", "parla-call-pcm-worklet");
      put("script", "track-processor", "src", "parla-call-track-processor");
      const glue = await import(meta("parla-call-js"));
      await glue.default({ module_or_path: meta("parla-call-wasm") });
      return glue;
    })().catch((error) => {
      // A failed load may be tried again (the network was away).
      loading = undefined;
      throw error;
    }));
  globalThis.parlaCall = Object.freeze({ load: loadCall });
  try {
    const glue = await import(meta("parla-js"));
    await glue.default({ module_or_path: meta("parla-wasm") });
  } catch (error) {
    console.error(error);
    setState("failed", words.failed);
  }
}
