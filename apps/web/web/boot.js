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

// The theme follows the browser (an event, not a timer).
const dark = matchMedia("(prefers-color-scheme: dark)");
const applyTheme = () => {
  document.documentElement.dataset.theme = dark.matches ? "dark" : "light";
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

const meta = (name) => document.querySelector(`meta[name="${name}"]`)?.content ?? "";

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
  try {
    const glue = await import(meta("parla-js"));
    await glue.default({ module_or_path: meta("parla-wasm") });
  } catch (error) {
    console.error(error);
    setState("failed", words.failed);
  }
}
