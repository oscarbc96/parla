import { readFile } from "node:fs/promises";
import { join } from "node:path";

/** The macOS downloads of a release: one per architecture, and both in one. */
export type MacVariant = "arm64" | "x86_64" | "universal";

/** The variants in the order the downloads page lists them. */
export const macVariants: MacVariant[] = ["arm64", "x86_64", "universal"];

/** The dmg URL of each variant a release published. */
export type MacDmgs = Partial<Record<MacVariant, string>>;

/** The Windows installers and Linux packages a release can publish, in page order. */
const packageSuffixes = {
  windowsX64: "-windows-x86_64-setup.exe",
  windowsArm64: "-windows-arm64-setup.exe",
  debX64: "-linux-x86_64.deb",
  debArm64: "-linux-arm64.deb",
  appImageX64: "-linux-x86_64.AppImage",
  appImageArm64: "-linux-arm64.AppImage",
};

export type PackageKind = keyof typeof packageSuffixes;

export interface LatestRelease {
  version: string;
  /** The universal dmg: every release has one. */
  dmgUrl: string;
  /** Every dmg the release published; older releases have the universal one only. */
  dmgs: MacDmgs;
  /** The Windows and Linux downloads this release published. */
  packages: { kind: PackageKind; url: string }[];
  sumsUrl: string;
  date: string;
}

/** One published release in the downloads history table. */
export interface ReleaseEntry {
  version: string;
  date: string;
  /** The release page on GitHub, when the payload has one. */
  url?: string;
  /** Universal macOS DMG, when the release shipped one. */
  dmgUrl?: string;
  /** Every macOS DMG the release shipped. */
  dmgs?: MacDmgs;
  /** SHA256SUMS asset, when present. */
  sumsUrl?: string;
}

/** A release as the GitHub API returns it, or as the changelog fixture stores it. */
interface HistoryPayload extends ReleasePayload {
  id?: string;
  title?: string;
  content?: string;
  url?: string;
  date?: string;
}

/**
 * Whether a release tag belongs to the Parla desktop app: `desktop-v1.2.3`, or the older
 * `client-v1.2.3` and `v1.2.3`, optionally with a prerelease suffix such as
 * `-rc.1`. Plugin, SDK and index releases (`client-plugin-giphy-v1.0.0`,
 * `giphy-v0.2.0`, `plugin-sdk-v0.1.0`, `client-plugins-index`) share the repository's
 * releases; the site lists only the desktop app.
 */
export function isDesktopTag(tag: string | undefined | null): boolean {
  return (
    typeof tag === "string" &&
    /^(?:desktop-|client-)?v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(tag)
  );
}

/**
 * The version a desktop tag shows on the site, `v1.2.3` for both tag forms;
 * any other text is returned as is.
 */
export function desktopVersion(tag: string): string {
  return isDesktopTag(tag) ? tag.replace(/^(?:desktop|client)-/, "") : tag;
}

/** File name of the DMG in `dmgUrl`. */
export function dmgFileName(dmgUrl: string): string {
  return decodeURIComponent(dmgUrl.split("/").pop() ?? "");
}

interface ReleaseAsset {
  name?: string;
  browser_download_url?: string;
}

interface ReleasePayload {
  draft?: boolean;
  prerelease?: boolean;
  tag_name?: string;
  name?: string;
  published_at?: string;
  created_at?: string;
  html_url?: string;
  assets?: ReleaseAsset[];
}

function warn(message: string, error?: unknown) {
  const detail = error instanceof Error ? `: ${error.message}` : "";
  console.warn(`[parla-site] ${message}${detail}`);
}

function pickAsset(
  assets: ReleaseAsset[],
  predicate: (name: string) => boolean,
): string | undefined {
  for (const asset of assets) {
    const name = asset.name ?? "";
    if (predicate(name) && asset.browser_download_url) {
      return asset.browser_download_url;
    }
  }
  return undefined;
}

function pickDmgs(assets: ReleaseAsset[]): MacDmgs {
  const dmgs: MacDmgs = {};
  for (const variant of macVariants) {
    const url = pickAsset(assets, (name) =>
      name.endsWith(`-macos-${variant}.dmg`),
    );
    if (url) dmgs[variant] = url;
  }
  return dmgs;
}

function pickPackages(assets: ReleaseAsset[]): LatestRelease["packages"] {
  return (Object.keys(packageSuffixes) as PackageKind[]).flatMap((kind) => {
    const url = pickAsset(assets, (name) =>
      name.endsWith(packageSuffixes[kind]),
    );
    return url ? [{ kind, url }] : [];
  });
}

/**
 * Every published release, newest first, from the release data the changelog
 * reads (`PARLA_RELEASES_FILE`, then `.releases.json`). Handles one array or
 * one array per page, as `gh api --paginate --slurp` writes them. Returns an
 * empty list for a missing file or any read error: the page then omits the
 * table.
 */
export async function releaseHistory(path?: string): Promise<ReleaseEntry[]> {
  const file =
    path ??
    process.env.PARLA_RELEASES_FILE ??
    join(process.cwd(), ".releases.json");
  try {
    const raw = JSON.parse(await readFile(file, "utf8")) as unknown;
    if (!Array.isArray(raw)) return [];
    const entries: ReleaseEntry[] = [];
    for (const entry of raw.flat() as HistoryPayload[]) {
      if (!entry || entry.draft || entry.prerelease) continue;
      const tag = entry.tag_name ?? entry.id;
      if (tag !== undefined && !isDesktopTag(tag)) continue;
      const name = entry.tag_name ?? entry.name ?? entry.id ?? entry.title;
      if (!name) continue;
      const version = desktopVersion(name);
      const assets = Array.isArray(entry.assets) ? entry.assets : [];
      entries.push({
        version,
        date: entry.published_at ?? entry.created_at ?? entry.date ?? "",
        url: entry.html_url ?? entry.url,
        dmgUrl: pickAsset(assets, (name) =>
          name.endsWith("-macos-universal.dmg"),
        ),
        dmgs: pickDmgs(assets),
        sumsUrl: pickAsset(
          assets,
          (name) => name === "SHA256SUMS" || name.endsWith("SHA256SUMS"),
        ),
      });
    }
    return entries.sort((a, b) =>
      a.date < b.date ? 1 : a.date > b.date ? -1 : 0,
    );
  } catch (error) {
    const code = (error as { code?: string } | null)?.code;
    if (code !== "ENOENT") warn("could not read the release history", error);
    return [];
  }
}

/** The newest beta build: a GitHub prerelease tagged `desktop-vX.Y.Z-beta.N`. */
export interface BetaRelease {
  /** `v1.2.3-beta.4`, as the site shows versions. */
  version: string;
  /** The release page on GitHub. */
  url: string;
  /** Every macOS dmg the beta published. */
  dmgs: MacDmgs;
  date: string;
}

const betaTag = /^desktop-v(\d+)\.(\d+)\.(\d+)-beta\.(\d+)$/;

/**
 * The newest beta prerelease in the release list (`PARLA_RELEASES_FILE`, then
 * `.releases.json`), by version number rather than date or list position.
 * `null` when there is none, or the file is missing or unreadable: the page
 * then links to the prereleases on GitHub instead.
 */
export async function latestBetaRelease(
  path?: string,
): Promise<BetaRelease | null> {
  const file =
    path ??
    process.env.PARLA_RELEASES_FILE ??
    join(process.cwd(), ".releases.json");
  try {
    const raw = JSON.parse(await readFile(file, "utf8")) as unknown;
    if (!Array.isArray(raw)) return null;
    let best: { key: number[]; entry: HistoryPayload } | undefined;
    for (const entry of raw.flat() as HistoryPayload[]) {
      if (!entry || entry.draft || !entry.prerelease) continue;
      const match = betaTag.exec(entry.tag_name ?? "");
      if (!match) continue;
      const key = match.slice(1).map(Number);
      if (!best || compareKeys(key, best.key) > 0) best = { key, entry };
    }
    if (!best) return null;
    const { entry } = best;
    const assets = Array.isArray(entry.assets) ? entry.assets : [];
    const tag = entry.tag_name as string;
    return {
      version: desktopVersion(tag),
      url:
        entry.html_url ??
        `https://github.com/oscarbc96/parla/releases/tag/${tag}`,
      dmgs: pickDmgs(assets),
      date: entry.published_at ?? entry.created_at ?? "",
    };
  } catch (error) {
    const code = (error as { code?: string } | null)?.code;
    if (code !== "ENOENT") warn("could not read the beta release data", error);
    return null;
  }
}

/** A non-desktop component that ships betas: `server`, `web`, `android` or a client plugin's id. */
export type BetaComponent = string;

/** Server, web and android first, then the client plugins by id. */
function compareComponents(a: string, b: string): number {
  const rank = (c: string) =>
    c === "server" ? 0 : c === "web" ? 1 : c === "android" ? 2 : 3;
  return rank(a) - rank(b) || a.localeCompare(b);
}

/** The newest beta of one component: a GitHub prerelease `<tag-prefix>-vX.Y.Z-beta.N`. */
export interface ComponentBeta {
  component: BetaComponent;
  /** `v1.2.3-beta.4`. */
  version: string;
  /** The prerelease page on GitHub. */
  url: string;
  date: string;
}

const componentTag =
  /^(server|web|android|client-plugin-([a-z0-9]+(?:-[a-z0-9]+)*))-v(\d+)\.(\d+)\.(\d+)-beta\.(\d+)$/;

/**
 * The newest beta of the server, the web app, Android and each client plugin, by
 * version number, the server, web and Android first, then the plugins by id. Components without a beta are left out.
 * Drafts, stable releases and the desktop app (see `latestBetaRelease`) are
 * ignored. Empty for a missing or unreadable file.
 */
export async function latestComponentBetas(
  path?: string,
): Promise<ComponentBeta[]> {
  const file =
    path ??
    process.env.PARLA_RELEASES_FILE ??
    join(process.cwd(), ".releases.json");
  try {
    const raw = JSON.parse(await readFile(file, "utf8")) as unknown;
    if (!Array.isArray(raw)) return [];
    const best = new Map<
      BetaComponent,
      { key: number[]; entry: HistoryPayload }
    >();
    for (const entry of raw.flat() as HistoryPayload[]) {
      if (!entry || entry.draft || !entry.prerelease) continue;
      const match = componentTag.exec(entry.tag_name ?? "");
      if (!match) continue;
      const component = (match[2] ?? match[1]) as BetaComponent;
      const key = match.slice(3).map(Number);
      const current = best.get(component);
      if (!current || compareKeys(key, current.key) > 0) {
        best.set(component, { key, entry });
      }
    }
    return [...best.keys()].sort(compareComponents).flatMap((component) => {
      const found = best.get(component);
      if (!found) return [];
      const tag = found.entry.tag_name as string;
      return [
        {
          component,
          version: tag.replace(/^.*?-(v\d)/, "$1"),
          url:
            found.entry.html_url ??
            `https://github.com/oscarbc96/parla/releases/tag/${tag}`,
          date: found.entry.published_at ?? found.entry.created_at ?? "",
        },
      ];
    });
  } catch (error) {
    const code = (error as { code?: string } | null)?.code;
    if (code !== "ENOENT") warn("could not read the beta release data", error);
    return [];
  }
}

function compareKeys(a: number[], b: number[]): number {
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return a[i] - b[i];
  }
  return 0;
}

/**
 * Latest installable macOS release, or `null` when none is available.
 * Reads `PARLA_RELEASE_FILE`, then `.release.json` in the current working
 * directory. Returns `null` for a missing file, a draft or pre-release, a
 * release that is not the desktop app's, or a release without a universal DMG.
 */
export async function latestRelease(
  path?: string,
): Promise<LatestRelease | null> {
  const file =
    path ??
    process.env.PARLA_RELEASE_FILE ??
    join(process.cwd(), ".release.json");
  try {
    const raw = await readFile(file, "utf8");
    const data = JSON.parse(raw) as ReleasePayload;
    if (data.draft || data.prerelease) return null;
    if (data.tag_name !== undefined && !isDesktopTag(data.tag_name))
      return null;
    const name = data.tag_name ?? data.name;
    if (!name) return null;
    const version = desktopVersion(name);
    const assets = Array.isArray(data.assets) ? data.assets : [];
    const dmgs = pickDmgs(assets);
    const dmgUrl = dmgs.universal;
    if (!dmgUrl) return null;
    const sumsUrl =
      pickAsset(
        assets,
        (name) => name === "SHA256SUMS" || name.endsWith("SHA256SUMS"),
      ) ?? "";
    const date = data.published_at ?? data.created_at ?? "";
    const packages = pickPackages(assets);
    return { version, dmgUrl, dmgs, packages, sumsUrl, date };
  } catch (error) {
    const code = (error as { code?: string } | null)?.code;
    if (code !== "ENOENT") warn("could not read the release data", error);
    return null;
  }
}

/** One download per sums file: the page and the tests may ask many times. */
const sums = new Map<string, Promise<string | undefined>>();

async function fetchSums(sumsUrl: string): Promise<string | undefined> {
  try {
    const res = await fetch(sumsUrl, { signal: AbortSignal.timeout(4000) });
    if (!res.ok) {
      warn(`checksum unavailable (HTTP ${res.status})`);
      return undefined;
    }
    return await res.text();
  } catch {
    // A missing checksum is not a reason to fail the build.
    return undefined;
  }
}

function findChecksum(text: string, dmgName: string): string | undefined {
  for (const line of text.split("\n")) {
    const [hash, ...rest] = line.trim().split(/\s+/);
    const name = rest.join(" ").replace(/^\*/, "");
    if (hash && name === dmgName && /^[0-9a-f]{64}$/i.test(hash)) {
      return hash.toLowerCase();
    }
  }
  return undefined;
}

/**
 * SHA-256 of a DMG of the release (the universal one unless `dmgUrl` names
 * another), read from the release's `SHA256SUMS` asset. `undefined` without an
 * asset or when the file cannot be read; the downloads page then shows the
 * attestation command alone.
 */
export async function releaseChecksum(
  release: LatestRelease,
  dmgUrl: string = release.dmgUrl,
): Promise<string | undefined> {
  const name = dmgFileName(dmgUrl);
  if (!release.sumsUrl || !name) return undefined;
  let text = sums.get(release.sumsUrl);
  if (!text) {
    text = fetchSums(release.sumsUrl);
    sums.set(release.sumsUrl, text);
  }
  const body = await text;
  return body === undefined ? undefined : findChecksum(body, name);
}
