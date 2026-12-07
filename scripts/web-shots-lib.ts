// Pure helpers of scripts/web-shots.ts (tested in web-shots-lib.test.ts): the
// session the browser app keeps in sessionStorage, the fixture conversation,
// the content types of the dist files and the page's placeholders. Nothing here
// touches the network, the disk or the browser.

export const DEV_TOKENS = { alice: "tok-alice", bob: "tok-bob" } as const;

/** `PARLA_SERVER_DEV_TOKENS` value for the fixture server. */
export function devTokensEnv(tokens: Record<string, string> = DEV_TOKENS): string {
  return Object.entries(tokens)
    .map(([handle, token]) => `${handle}=${token}`)
    .join(",");
}

export type SessionInfo = {
  /** The server address the page was reached at (its origin). */
  address: string;
  /** `GET /v1/session` of the dev token. */
  session: {
    user: { id: string };
    workspaces: { id: string; name: string }[];
  };
  token: string;
};

/**
 * The sessionStorage entries of a signed-in tab, as
 * crates/providers/native/web/src/storage.rs and sign_in.rs write them: the
 * account list (`parla.native.accounts`) and the tokens of the workspace
 * (`parla.native.secret.native.<workspace>`). The dev token goes in as the
 * access token (the server takes it as a bearer): a dev token is not a
 * refresh token, and the app uses the access token it finds until the server
 * refuses it.
 */
export function storageEntries(info: SessionInfo): Record<string, string> {
  const ws = info.session.workspaces[0];
  if (!ws) throw new Error("the dev token has no workspace");
  return {
    "parla.native.accounts": JSON.stringify({
      accounts: [
        {
          workspace: ws.id,
          name: ws.name,
          address: info.address,
          user_id: info.session.user.id,
        },
      ],
    }),
    [`parla.native.secret.native.${ws.id}`]: JSON.stringify({ v: 1, access: info.token }),
  };
}

/** A script for `Page.addScriptToEvaluateOnNewDocument` that seeds the tab. */
export function seedScript(entries: Record<string, string>): string {
  return `try { for (const [k, v] of Object.entries(${JSON.stringify(entries)})) sessionStorage.setItem(k, v); } catch (_) {}`;
}

export type FixtureMessage = { as: keyof typeof DEV_TOKENS; text: string };

/** What `general` holds on top of the server's demo data, oldest first. */
export const fixtureMessages: FixtureMessage[] = [
  { as: "bob", text: "Morning, everyone. The build is green again." },
  { as: "alice", text: "Thanks Bob. I am cutting the release candidate after lunch." },
  { as: "bob", text: "I will write the notes while it builds." },
  { as: "alice", text: "Please keep them short: what changed, and what to try." },
  { as: "bob", text: "Will do. Anything else for the agenda?" },
];

/** Text typed into the composer for the composer shot. */
export const composerText = "Sounds good, I will review the notes before it ships.";

/** Variables a fixture server may inherit; every other one (notably PARLA_SERVER_*) is dropped. */
export const INHERITED_ENV = ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL", "USER"] as const;

/** The fixture server's environment: a few neutral variables plus what the run sets, nothing else. */
export function fixtureEnv(parent: Record<string, string | undefined>, set: Record<string, string>): Record<string, string> {
  const env: Record<string, string> = {};
  for (const k of INHERITED_ENV) {
    const v = parent[k];
    if (v !== undefined) env[k] = v;
  }
  return { ...env, ...set };
}

export const contentTypes: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".css": "text/css",
  ".wasm": "application/wasm",
  ".woff2": "font/woff2",
  ".ttf": "font/ttf",
  ".json": "application/json",
  ".svg": "image/svg+xml",
  ".png": "image/png",
};

export function contentType(path: string): string {
  const dot = path.lastIndexOf(".");
  return (dot >= 0 ? contentTypes[path.slice(dot)] : undefined) ?? "application/octet-stream";
}

/** The page the server would serve behind `origin`: its placeholders filled. */
export function fillIndex(html: string, origin: string): string {
  return html.replaceAll("@BASE@", `${origin}/app/`).replaceAll("@PATH@", "/app/");
}

/** The dist file a request path under `/app/` asks for; null outside it or for a path that climbs. */
export function distPath(pathname: string): string | null {
  if (!pathname.startsWith("/app/") && pathname !== "/app") return null;
  const rest = pathname.slice("/app".length).replace(/^\/+/, "");
  if (rest.split("/").includes("..")) return null;
  return rest === "" ? "index.html" : rest;
}

/** Whether two consecutive captures (base64 PNG) mean the canvas stopped changing. */
export function settled(previous: string | null, current: string): boolean {
  return previous !== null && previous === current;
}
