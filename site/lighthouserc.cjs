/**
 * Lighthouse CI: runs against the built `dist/` served from the root.
 * Budgets live here.
 */
const port = 4173;
const origin = `http://localhost:${port}`;
const locales = ["", "es/", "ca/"]; // keep in step with src/i18n/config.json
const pages = ["", "docs/install/", "changelog/"];

const urls = locales.flatMap((l) => pages.map((p) => `${origin}/${l}${p}`));

const score = (min) => ["error", { minScore: min }];
const bytes = (max) => ["error", { maxNumericValue: max }];

const common = {
    "categories:performance": score(0.95),
    "categories:accessibility": score(0.95),
    "categories:best-practices": score(0.95),
    "categories:seo": score(1),
    "cumulative-layout-shift": ["error", { maxNumericValue: 0.02 }],
};

module.exports = {
    ci: {
        collect: {
            url: urls,
            // Assertions take each URL's best run. A shared CI runner can
            // stall one page's runs (scores 0.77, 0.93, 0.89 against 1.0
            // locally); five runs keep the 0.95 floor without that flake.
            numberOfRuns: 5,
            startServerCommand: `bun scripts/serve-dist.ts ${port}`,
            startServerReadyPattern: "serving dist",
            settings: { chromeFlags: "--no-sandbox --headless=new" },
        },
        assert: {
            assertMatrix: [
                // Static pages: no JavaScript files (only small inline snippets).
                {
                    matchingUrlPattern:
                        "^https?://[^/]+/((es|ca)/)?(changelog/)?$",
                    assertions: {
                        ...common,
                        "resource-summary:script:size": bytes(0),
                        "resource-summary:stylesheet:size": bytes(20000),
                    },
                },
                // Docs: the Fumadocs island is the only JavaScript.
                {
                    matchingUrlPattern: "^https?://[^/]+/((es|ca)/)?docs/",
                    assertions: {
                        ...common,
                        "resource-summary:script:size": bytes(230000),
                        "resource-summary:stylesheet:size": bytes(20000),
                    },
                },
            ],
        },
        upload: { target: "filesystem", outputDir: ".lighthouseci" },
    },
};
