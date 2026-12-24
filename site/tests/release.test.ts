import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  desktopVersion,
  dmgFileName,
  isDesktopTag,
  latestBetaRelease,
  latestComponentBetas,
  latestRelease,
  releaseChecksum,
  releaseHistory,
} from "../src/lib/release";
import { buildSite } from "./build";

const releaseOut = "dist-tests/release";
const noReleaseOut = "dist-tests/release-none";
const betaOut = "dist-tests/release-beta";

let dir = "";

beforeAll(async () => {
  dir = await mkdtemp(join(tmpdir(), "parla-release-"));
  rmSyncDirs();
  await Promise.all([
    buildSite(releaseOut, {
      PARLA_RELEASE_FILE: "tests/fixtures/release.json",
      PARLA_CHANGELOG_FIXTURE: "tests/fixtures/no-releases.json",
      PARLA_STARS_FIXTURE: "none",
    }),
    buildSite(betaOut, {
      PARLA_RELEASE_FILE: "tests/fixtures/release.json",
      PARLA_RELEASES_FILE: "tests/fixtures/releases-beta.json",
      PARLA_CHANGELOG_FIXTURE: "tests/fixtures/no-releases.json",
      PARLA_STARS_FIXTURE: "none",
    }),
    buildSite(noReleaseOut, {
      PARLA_RELEASE_FILE: join(dir, "missing.json"),
      PARLA_CHANGELOG_FIXTURE: "tests/fixtures/no-releases.json",
      PARLA_STARS_FIXTURE: "none",
    }),
  ]);
}, 240_000);

afterAll(async () => {
  if (dir) await rm(dir, { recursive: true, force: true });
});

function rmSyncDirs() {
  // cleaned by caller context via buildSite targets living under dist-tests
}

const read = (out: string, file: string) => Bun.file(`${out}/${file}`).text();

describe("latestRelease", () => {
  test("reads the fixture", async () => {
    const release = await latestRelease("tests/fixtures/release.json");
    expect(release).not.toBeNull();
    expect(release!.version).toBe("v0.1.0");
    expect(release!.dmgUrl).toContain("Parla-0.1.0-macos-universal.dmg");
    expect(release!.sumsUrl).toContain("SHA256SUMS");
    expect(release!.date).toBe("2031-06-01T12:00:00Z");
  });

  test("offers the Apple silicon, Intel and universal dmgs", async () => {
    const release = await latestRelease("tests/fixtures/release.json");
    expect(release!.dmgs.arm64).toContain("Parla-0.1.0-macos-arm64.dmg");
    expect(release!.dmgs.x86_64).toContain("Parla-0.1.0-macos-x86_64.dmg");
    expect(release!.dmgs.universal).toBe(release!.dmgUrl);
  });

  test("offers the Windows installers and the Linux packages", async () => {
    const release = await latestRelease("tests/fixtures/release.json");
    expect(
      release!.packages.map((p) => [p.kind, p.url.split("/").pop()]),
    ).toEqual([
      ["windowsX64", "Parla-0.1.0-windows-x86_64-setup.exe"],
      ["windowsArm64", "Parla-0.1.0-windows-arm64-setup.exe"],
      ["debX64", "Parla-0.1.0-linux-x86_64.deb"],
      ["debArm64", "Parla-0.1.0-linux-arm64.deb"],
      ["appImageX64", "Parla-0.1.0-linux-x86_64.AppImage"],
      ["appImageArm64", "Parla-0.1.0-linux-arm64.AppImage"],
    ]);
  });

  test("a release from before the per-architecture dmgs offers the universal one only", async () => {
    const base = JSON.parse(
      await Bun.file("tests/fixtures/release.json").text(),
    ) as { assets: { name: string }[] };
    const file = join(dir, "universal-only.json");
    await writeFile(
      file,
      JSON.stringify({
        ...base,
        assets: base.assets.filter((a) => !/arm64|x86_64/.test(a.name)),
      }),
    );
    const release = await latestRelease(file);
    expect(release!.dmgUrl).toContain("macos-universal.dmg");
    expect(release!.dmgs.arm64).toBeUndefined();
    expect(release!.dmgs.x86_64).toBeUndefined();
  });

  test("is null with an architecture dmg but no universal one", async () => {
    const base = JSON.parse(
      await Bun.file("tests/fixtures/release.json").text(),
    ) as { assets: { name: string }[] };
    const file = join(dir, "arch-only.json");
    await writeFile(
      file,
      JSON.stringify({
        ...base,
        assets: base.assets.filter((a) => !/universal/.test(a.name)),
      }),
    );
    expect(await latestRelease(file)).toBeNull();
  });

  test("shows a desktop-v release by its version", async () => {
    const base = JSON.parse(
      await Bun.file("tests/fixtures/release.json").text(),
    ) as Record<string, unknown>;
    const file = join(dir, "client-tag.json");
    await writeFile(
      file,
      JSON.stringify({ ...base, tag_name: "desktop-v0.1.0" }),
    );
    expect((await latestRelease(file))?.version).toBe("v0.1.0");
    await writeFile(
      file,
      JSON.stringify({ ...base, tag_name: "client-plugin-giphy-v1.0.0" }),
    );
    expect(await latestRelease(file)).toBeNull();
  });

  test("is null for prerelease, draft or missing asset", async () => {
    const base = JSON.parse(
      await Bun.file("tests/fixtures/release.json").text(),
    ) as Record<string, unknown>;

    const prerelease = join(dir, "prerelease.json");
    await writeFile(prerelease, JSON.stringify({ ...base, prerelease: true }));
    expect(await latestRelease(prerelease)).toBeNull();

    const draft = join(dir, "draft.json");
    await writeFile(draft, JSON.stringify({ ...base, draft: true }));
    expect(await latestRelease(draft)).toBeNull();

    const noAsset = join(dir, "no-asset.json");
    await writeFile(
      noAsset,
      JSON.stringify({
        ...base,
        assets: [
          {
            name: "Parla-0.1.0-linux.tar.gz",
            browser_download_url: "https://example.test/linux.tar.gz",
          },
        ],
      }),
    );
    expect(await latestRelease(noAsset)).toBeNull();
  });

  test("is null when the file is missing", async () => {
    expect(await latestRelease(join(dir, "absent.json"))).toBeNull();
  });

  test("is null for a plugin release", async () => {
    const base = JSON.parse(
      await Bun.file("tests/fixtures/release.json").text(),
    ) as Record<string, unknown>;
    const plugin = join(dir, "plugin-latest.json");
    await writeFile(
      plugin,
      JSON.stringify({ ...base, tag_name: "giphy-v0.2.0", name: "giphy" }),
    );
    expect(await latestRelease(plugin)).toBeNull();
  });
});

describe("released platforms and plugins", () => {
  const locales = ["", "es/", "ca/"];

  test("downloads offers every released Windows and Linux package", async () => {
    for (const prefix of locales) {
      const html = await read(releaseOut, `${prefix}downloads/index.html`);
      for (const file of [
        "windows-x86_64-setup.exe",
        "windows-arm64-setup.exe",
        "linux-x86_64.deb",
        "linux-arm64.deb",
        "linux-x86_64.AppImage",
        "linux-arm64.AppImage",
      ]) {
        expect(html).toContain(`Parla-0.1.0-${file}"`);
      }
    }
    const en = await read(releaseOut, "downloads/index.html");
    expect(en).toContain("Not code-signed");
  });

  test("no page says installers come later or that plugins are planned", async () => {
    const stale =
      /installers later|Windows and Linux follow|Planned:|instaladores (llegarán|más adelante)|Previsto:|instal·ladors (arribaran|més endavant)|Després arriben|Después llegan|Previst:/;
    for (const out of [releaseOut, noReleaseOut]) {
      for (const prefix of locales) {
        for (const page of ["index.html", "downloads/index.html"]) {
          expect(await read(out, `${prefix}${page}`)).not.toMatch(stale);
        }
      }
    }
  });

  test("home describes the released plugins", async () => {
    const html = await read(releaseOut, "index.html");
    for (const name of [
      "GIF search",
      "GitHub, Linear, Jira and Notion",
      "Excalidraw",
    ]) {
      expect(html).toContain(name);
    }
  });
});

describe("isDesktopTag", () => {
  test("accepts client tags, with or without a prerelease suffix", () => {
    for (const tag of [
      "v0.0.7",
      "v1.20.300",
      "v0.2.0-rc.1",
      "client-v0.0.8",
      "desktop-v0.0.8",
      "desktop-v0.2.0-rc.1",
    ]) {
      expect(isDesktopTag(tag)).toBe(true);
    }
  });

  test("rejects plugin, SDK and index tags", () => {
    for (const tag of [
      "giphy-v0.2.0",
      "klipy-v0.1.1",
      "github-v0.1.0",
      "plugin-sdk-v0.1.0",
      "client-plugins-index",
      "client-plugin-giphy-v1.0.0",
      "desktop-v0.1",
      "client-0.1.0",
      "0.1.0",
      "v0.1",
      "",
      undefined,
    ]) {
      expect(isDesktopTag(tag)).toBe(false);
    }
  });
});

describe("desktopVersion", () => {
  test("shows a client tag as v<version>, whichever form it has", () => {
    expect(desktopVersion("v0.0.7")).toBe("v0.0.7");
    expect(desktopVersion("client-v0.0.8")).toBe("v0.0.8");
    expect(desktopVersion("desktop-v0.0.8")).toBe("v0.0.8");
    expect(desktopVersion("desktop-v0.2.0-rc.1")).toBe("v0.2.0-rc.1");
    expect(desktopVersion("Parla 0.1.0")).toBe("Parla 0.1.0");
  });
});

describe("latestBetaRelease", () => {
  test("picks the newest desktop beta prerelease, skipping drafts, stable and plugins", async () => {
    const beta = await latestBetaRelease("tests/fixtures/releases-beta.json");
    expect(beta?.version).toBe("v0.2.0-beta.3");
    expect(beta?.url).toContain("/releases/tag/desktop-v0.2.0-beta.3");
    expect(beta?.dmgs.arm64).toContain("Parla-0.2.0-beta.3-macos-arm64.dmg");
    expect(beta?.dmgs.universal).toContain("macos-universal.dmg");
  });

  test("orders betas by number, not by date or list position", async () => {
    const file = join(dir, "beta-order.json");
    const at = (n: number, published_at: string) => ({
      tag_name: `desktop-v0.2.0-beta.${n}`,
      prerelease: true,
      published_at,
    });
    await writeFile(
      file,
      JSON.stringify([
        [at(2, "2031-01-03T00:00:00Z")],
        [at(10, "2031-01-02T00:00:00Z")],
      ]),
    );
    expect((await latestBetaRelease(file))?.version).toBe("v0.2.0-beta.10");
  });

  test("is null without prereleases, without the file, or on a bad file", async () => {
    expect(await latestBetaRelease("tests/fixtures/releases.json")).toBeNull();
    expect(await latestBetaRelease(join(dir, "missing.json"))).toBeNull();
    const bad = join(dir, "beta-bad.json");
    await writeFile(bad, "{not json");
    expect(await latestBetaRelease(bad)).toBeNull();
  });
});

describe("latestComponentBetas", () => {
  test("picks the newest beta of server, web and each plugin by version, skipping desktop, drafts and stable", async () => {
    const file = join(dir, "component-betas.json");
    const at = (tag: string, extra = {}) => ({
      tag_name: tag,
      prerelease: true,
      published_at: "2031-01-01T00:00:00Z",
      html_url: `https://example.test/${tag}`,
      ...extra,
    });
    await writeFile(
      file,
      JSON.stringify([
        [
          at("server-v0.3.0-beta.2"),
          at("server-v0.3.0-beta.10"),
          at("server-v0.3.0-beta.11", { draft: true }),
          at("web-v0.1.1-beta.1"),
          at("android-v0.0.2-beta.1"),
          at("android-v0.0.2-beta.2"),
          at("ios-v0.0.2-beta.1"),
          at("client-plugin-giphy-v1.0.1-beta.3"),
          at("client-plugin-giphy-v1.0.1-beta.4"),
          at("client-plugin-my-new-plugin-v0.4.0-beta.1"),
          at("desktop-v0.2.0-beta.1"),
          { tag_name: "server-v0.2.0", prerelease: false },
          at("nightly"),
        ],
      ]),
    );
    const betas = await latestComponentBetas(file);
    expect(betas.map((b) => [b.component, b.version])).toEqual([
      ["server", "v0.3.0-beta.10"],
      ["web", "v0.1.1-beta.1"],
      ["android", "v0.0.2-beta.2"],
      ["giphy", "v1.0.1-beta.4"],
      ["my-new-plugin", "v0.4.0-beta.1"],
    ]);
    expect(betas[0].url).toBe("https://example.test/server-v0.3.0-beta.10");
  });

  test("is empty without the file or on a bad file", async () => {
    expect(await latestComponentBetas(join(dir, "missing.json"))).toEqual([]);
    const bad = join(dir, "cb-bad.json");
    await writeFile(bad, "{nope");
    expect(await latestComponentBetas(bad)).toEqual([]);
  });
});

describe("releaseHistory", () => {
  test("lists old v and new desktop-v releases by version, without plugins", async () => {
    const file = join(dir, "history-mixed.json");
    await writeFile(
      file,
      JSON.stringify([
        { tag_name: "desktop-v0.0.8", published_at: "2031-02-01T00:00:00Z" },
        {
          tag_name: "client-plugin-giphy-v1.0.0",
          published_at: "2031-03-01T00:00:00Z",
        },
        { tag_name: "v0.0.7", published_at: "2031-01-01T00:00:00Z" },
      ]),
    );
    const entries = await releaseHistory(file);
    expect(entries.map((entry) => entry.version)).toEqual(["v0.0.8", "v0.0.7"]);
  });

  test("reads the changelog fixture and skips prereleases", async () => {
    const entries = await releaseHistory("tests/fixtures/releases.json");
    expect(entries.map((entry) => entry.version)).toEqual(["v0.1.0"]);
    expect(entries[0].url).toContain("/releases/tag/v0.1.0");
    expect(entries[0].dmgUrl).toBeUndefined();
  });

  test("keeps the dmg and checksum assets, newest first", async () => {
    const file = join(dir, "history.json");
    const older = {
      tag_name: "v0.1.0",
      published_at: "2030-01-01T00:00:00Z",
      assets: [
        {
          name: "Parla-0.1.0-macos-universal.dmg",
          browser_download_url: "https://example.test/Parla-0.1.0.dmg",
        },
        {
          name: "SHA256SUMS",
          browser_download_url: "https://example.test/sums",
        },
      ],
    };
    const newer = {
      tag_name: "v0.2.0",
      published_at: "2031-01-01T00:00:00Z",
      assets: [
        {
          name: "Parla-0.2.0-macos-universal.dmg",
          browser_download_url: "https://example.test/Parla-0.2.0.dmg",
        },
        {
          name: "Parla-0.2.0-macos-arm64.dmg",
          browser_download_url: "https://example.test/Parla-0.2.0-arm64.dmg",
        },
        {
          name: "Parla-0.2.0-macos-arm64.dmg.minisig",
          browser_download_url:
            "https://example.test/Parla-0.2.0-arm64.dmg.minisig",
        },
      ],
    };
    await writeFile(file, JSON.stringify([[newer], [older]]));
    const entries = await releaseHistory(file);
    expect(entries.map((entry) => entry.version)).toEqual(["v0.2.0", "v0.1.0"]);
    expect(entries[0].dmgUrl).toBe("https://example.test/Parla-0.2.0.dmg");
    expect(entries[0].dmgs).toEqual({
      universal: "https://example.test/Parla-0.2.0.dmg",
      arm64: "https://example.test/Parla-0.2.0-arm64.dmg",
    });
    expect(entries[1].dmgs).toEqual({
      universal: "https://example.test/Parla-0.1.0.dmg",
    });
    expect(entries[1].sumsUrl).toBe("https://example.test/sums");
  });

  test("keeps only client releases", async () => {
    const file = join(dir, "history-mixed.json");
    const at = (tag_name: string, published_at: string) => ({
      tag_name,
      name: tag_name,
      published_at,
    });
    await writeFile(
      file,
      JSON.stringify([
        at("client-plugins-index", "2031-03-01T00:00:00Z"),
        at("giphy-v0.2.0", "2031-02-01T00:00:00Z"),
        at("v0.2.0", "2031-01-15T00:00:00Z"),
        at("plugin-sdk-v0.1.0", "2031-01-10T00:00:00Z"),
        at("v0.1.0", "2031-01-01T00:00:00Z"),
      ]),
    );
    const entries = await releaseHistory(file);
    expect(entries.map((entry) => entry.version)).toEqual(["v0.2.0", "v0.1.0"]);
  });

  test("is empty when the file is missing", async () => {
    expect(await releaseHistory(join(dir, "absent-history.json"))).toEqual([]);
  });
});

describe("releaseChecksum", () => {
  const hash = "a".repeat(64);
  const release = (sumsUrl: string) => ({
    version: "v0.1.0",
    dmgUrl: "https://example.test/download/Parla-0.1.0-macos-universal.dmg",
    dmgs: {
      universal:
        "https://example.test/download/Parla-0.1.0-macos-universal.dmg",
      arm64: "https://example.test/download/Parla-0.1.0-macos-arm64.dmg",
    },
    packages: [],
    sumsUrl,
    date: "",
  });

  test("reads the hash of another dmg of the release", async () => {
    const arm = "c".repeat(64);
    let requests = 0;
    const server = Bun.serve({
      port: 0,
      fetch: () => {
        requests++;
        return new Response(
          `${hash}  Parla-0.1.0-macos-universal.dmg\n${arm}  Parla-0.1.0-macos-arm64.dmg\n`,
        );
      },
    });
    try {
      const r = release(`http://localhost:${server.port}/SHA256SUMS`);
      expect(await releaseChecksum(r, r.dmgs.arm64)).toBe(arm);
      expect(await releaseChecksum(r, r.dmgs.universal)).toBe(hash);
      expect(await releaseChecksum(r)).toBe(hash);
      // One download of SHA256SUMS serves every dmg.
      expect(requests).toBe(1);
    } finally {
      server.stop(true);
    }
  });

  test("reads the hash of the dmg from SHA256SUMS", async () => {
    const server = Bun.serve({
      port: 0,
      fetch: () =>
        new Response(
          `${"b".repeat(64)}  Parla-0.9.0-macos-universal.dmg\n${hash}  Parla-0.1.0-macos-universal.dmg\n`,
        ),
    });
    try {
      expect(
        await releaseChecksum(
          release(`http://localhost:${server.port}/SHA256SUMS`),
        ),
      ).toBe(hash);
    } finally {
      server.stop(true);
    }
  });

  test("is undefined without the asset or on an HTTP error", async () => {
    expect(await releaseChecksum(release(""))).toBeUndefined();
    const server = Bun.serve({
      port: 0,
      fetch: () => new Response("missing", { status: 404 }),
    });
    try {
      expect(
        await releaseChecksum(
          release(`http://localhost:${server.port}/SHA256SUMS`),
        ),
      ).toBeUndefined();
    } finally {
      server.stop(true);
    }
  });

  test("dmgFileName reads the asset name", () => {
    expect(
      dmgFileName(
        "https://example.test/download/Parla-0.1.0-macos-universal.dmg",
      ),
    ).toBe("Parla-0.1.0-macos-universal.dmg");
  });
});

describe("release file discovery", () => {
  test("builds with site/.release.json present and no PARLA_RELEASE_FILE and sees the download button", async () => {
    const releaseFile = ".release.json";
    const out = "dist-tests/release-default-file";
    const raw = await Bun.file("tests/fixtures/release.json").text();
    await writeFile(releaseFile, raw);
    try {
      await buildSite(out, {
        PARLA_CHANGELOG_FIXTURE: "tests/fixtures/no-releases.json",
        PARLA_STARS_FIXTURE: "none",
      });
      const html = await read(out, "downloads/index.html");
      expect(html).toContain("Download for Apple silicon");
      expect(html).toContain("v0.1.0");
      expect(html).toContain("Parla-0.1.0-macos-universal.dmg");
      expect(html).not.toContain('data-testid="no-release"');
    } finally {
      await rm(releaseFile, { force: true });
    }
  }, 240_000);
});

describe("downloads and home pages", () => {
  test("show the download button with version when a release exists", async () => {
    const html = await read(releaseOut, "downloads/index.html");
    expect(html).toContain("v0.1.0");
    expect(html).toContain("Parla-0.1.0-macos-universal.dmg");
    expect(html).toContain("macOS 14 or later, Apple silicon and Intel");
    expect(html).toContain("SHA256SUMS");
    expect(html).toContain("gh attestation verify");
    // Three downloads, each verifiable under its own file name.
    for (const variant of ["arm64", "x86_64", "universal"]) {
      expect(html).toContain(
        `href="https://github.com/oscarbc96/parla/releases/download/v0.1.0/Parla-0.1.0-macos-${variant}.dmg"`,
      );
      expect(html).toContain(
        `gh attestation verify Parla-0.1.0-macos-${variant}.dmg --repo oscarbc96/parla`,
      );
    }
    expect(html).toContain("Download for Apple silicon");
    expect(html).toContain("Download for Intel");
    expect(html).toContain("Download universal");
    expect(html).not.toContain('data-testid="no-release"');

    const home = await read(releaseOut, "index.html");
    expect(home).toContain("Download for macOS");
    expect(home).toContain("v0.1.0");
  });

  test("list the latest beta per Mac build, and the beta note", async () => {
    const html = await read(betaOut, "downloads/index.html");
    expect(html).toContain('id="beta-title"');
    expect(html).toContain("v0.2.0-beta.3");
    expect(html).not.toContain("v0.2.0-beta.2");
    expect(html).toContain(
      'href="https://github.com/oscarbc96/parla/releases/download/desktop-v0.2.0-beta.3/Parla-0.2.0-beta.3-macos-arm64.dmg"',
    );
    expect(html).toContain("may break");
    // The stable release stays the main download, and betas stay out of the history.
    expect(html).toContain("Parla-0.1.0-macos-universal.dmg");
    for (const locale of ["es", "ca"]) {
      const localized = await read(betaOut, `${locale}/downloads/index.html`);
      expect(localized).toContain("v0.2.0-beta.3");
    }
  });

  test("list the latest beta of every other component with its prerelease link", async () => {
    const html = await read(betaOut, "downloads/index.html");
    expect(html).toContain('id="beta-components"');
    expect(html).toContain("server-v0.3.0-beta.2");
    expect(html).toContain("android-v0.0.2-beta.1");
    expect(html).toContain("client-plugin-giphy-v1.0.0-beta.1");
    expect(html).toContain("v1.0.0-beta.1");
    for (const locale of ["es", "ca"]) {
      const localized = await read(betaOut, `${locale}/downloads/index.html`);
      expect(localized).toContain('id="beta-components"');
      expect(localized).toContain("server-v0.3.0-beta.2");
    }
  });

  test("link to the GitHub prereleases when no beta is published", async () => {
    for (const out of [releaseOut, noReleaseOut]) {
      const html = await read(out, "downloads/index.html");
      expect(html).toContain('id="beta-title"');
      expect(html).toContain(
        "https://github.com/oscarbc96/parla/releases?q=prerelease%3Atrue",
      );
      expect(html).not.toContain("-beta.");
    }
  });

  test("show no-release text without a release", async () => {
    const html = await read(noReleaseOut, "downloads/index.html");
    expect(html).toContain('data-testid="no-release"');
    expect(html).toContain("Nothing published yet");
    expect(html).toContain("https://github.com/oscarbc96/parla/releases");
    expect(html).not.toContain("Download for macOS");

    const home = await read(noReleaseOut, "index.html");
    expect(home).toContain("Nothing published yet");
  });
});
