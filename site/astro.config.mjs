import { copyFile, glob, mkdir, readFile, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "astro/config";
import react from "@astrojs/react";
import fumadocs from "@fumadocs/astro";
import tailwindcss from "@tailwindcss/vite";
import i18nConfig from "./src/i18n/config.json" with { type: "json" };
import { allCollections, loadVersions } from "./src/lib/docs-versions.ts";
import { legacyBaseLinks } from "./src/lib/legacy-base-links.ts";
import { nextDocsLinks } from "./src/lib/next-links.ts";

const root = dirname(fileURLToPath(import.meta.url));
/** One Fumadocs collection for the working docs and one per frozen snapshot of a section. */
const docsCollections = Object.fromEntries(
  allCollections(loadVersions(root)).map(({ collection, dir }) => [
    collection,
    { dir },
  ]),
);
const schemaSource = resolve(
  root,
  "../crates/core/settings/tests/snapshots/settings.schema.json",
);
const schemaTarget = resolve(root, "public/settings.schema.json");
const actionsSource = resolve(
  root,
  "../apps/desktop/tests/snapshots/actions.json",
);
const actionsTarget = resolve(root, "public/actions.json");

const placeholderSchema = {
  $schema: "https://json-schema.org/draft/2020-12/schema",
  title: "Parla settings",
  type: "object",
};

async function copySettingsSchema() {
  await mkdir(dirname(schemaTarget), { recursive: true });
  if (existsSync(schemaSource)) {
    await copyFile(schemaSource, schemaTarget);
    return;
  }
  await writeFile(
    schemaTarget,
    `${JSON.stringify(placeholderSchema, null, 2)}\n`,
    "utf8",
  );
}

async function copyActionsSnapshot() {
  await mkdir(dirname(actionsTarget), { recursive: true });
  if (existsSync(actionsSource)) {
    await copyFile(actionsSource, actionsTarget);
    return;
  }
  await writeFile(actionsTarget, "[]\n", "utf8");
}

/**
 * The Fumadocs integration injects a view-transition script on every page, even
 * those with no island and no client router. Drop it from pages that hydrate
 * nothing so they ship zero JavaScript files.
 */
function stripIdlePageScript() {
  return {
    name: "parla-strip-idle-page-script",
    hooks: {
      "astro:build:done": async ({ dir }) => {
        const root = fileURLToPath(dir);
        const files = await glob("**/*.html", { cwd: root });
        for await (const rel of files) {
          const file = resolve(root, rel);
          const html = await readFile(file, "utf8");
          if (html.includes("<astro-island")) continue;
          const next = html.replace(
            /<script type="module" src="[^"]*\/_astro\/page\.[^"]+\.js"><\/script>/g,
            "",
          );
          if (next !== html) await writeFile(file, next, "utf8");
        }
      },
    },
  };
}

/** Publishes the settings schema and actions snapshot, with placeholders when absent. */
function settingsSchema() {
  return {
    name: "parla-settings-schema",
    hooks: {
      "astro:config:setup": async () => {
        await copySettingsSchema();
        await copyActionsSnapshot();
      },
      "astro:build:start": async () => {
        await copySettingsSchema();
        await copyActionsSnapshot();
      },
    },
  };
}

export default defineConfig({
  output: "static",
  site: "https://justparla.com",
  base: "/",
  trailingSlash: "always",
  build: { inlineStylesheets: "auto" },
  i18n: {
    defaultLocale: i18nConfig.defaultLocale,
    locales: i18nConfig.locales.map((locale) => locale.code),
    routing: { prefixDefaultLocale: false },
  },
  integrations: [
    react(),
    fumadocs({
      collections: docsCollections,
      components: "./src/components/mdx.tsx",
      includeProcessedMarkdown: true,
      mdastPlugins: [legacyBaseLinks, nextDocsLinks(root).plugin],
    }),
    settingsSchema(),
    stripIdlePageScript(),
  ],
  vite: {
    plugins: [tailwindcss()],
  },
});
