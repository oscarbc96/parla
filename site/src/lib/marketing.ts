/**
 * The four marketing pages. Text is in `marketing` of `src/i18n/*.ts`; this
 * table gives each card its link, in the same order as the text. Every claim on
 * these pages describes something released (tests/marketing.test.ts keeps the
 * two lists in step).
 */
import { repoUrl } from "@/lib/github";

export const marketingKeys = [
  "features",
  "apps",
  "plugins",
  "selfHost",
] as const;
export type MarketingKey = (typeof marketingKeys)[number];

export const marketingSlugs: Record<MarketingKey, string> = {
  features: "features",
  apps: "apps",
  plugins: "plugins",
  selfHost: "self-host",
};

export const marketingPath = (key: MarketingKey) => `/${marketingSlugs[key]}/`;

/** Links by section, then card. A `/path` is a page of this site; `""` has none. */
export const marketingLinks: Record<MarketingKey, string[][]> = {
  features: [
    [
      "/docs/messaging/",
      "/docs/messaging/",
      "/docs/messaging/",
      "/docs/files/",
    ],
    [
      "/docs/messaging/",
      "/docs/offline/",
      "/docs/notifications/",
      "/docs/keymap/",
      "/docs/settings/",
    ],
    ["/docs/calls/", "/docs/ai/", "/docs/ai/"],
  ],
  apps: [
    ["/downloads/", "/downloads/", "/downloads/"],
    ["/docs/web/"],
    ["/docs/mobile/ios/", "/docs/mobile/android/"],
  ],
  plugins: [
    [
      "/docs/gifs/",
      "/docs/plugins/github-previews/",
      "/docs/plugins/linear-previews/",
      "/docs/plugins/jira-previews/",
      "/docs/plugins/notion-previews/",
      "/docs/plugins/excalidraw/",
    ],
    ["/docs/plugins/", "/docs/plugins/install-and-manage/"],
    ["/docs/plugins/writing-plugins/"],
  ],
  selfHost: [
    [`${repoUrl}/releases?q=server-v&expanded=true`, "/docs/server/install/"],
    [
      "/docs/server/",
      "/docs/server/sign-in/",
      "/docs/server/calls/",
      "/docs/server/storage/",
      "/docs/server/import-export/",
    ],
    ["/docs/protocol/"],
  ],
};
