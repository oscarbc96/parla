# Changelog

## Unreleased

### Features

* **github-previewer:** the pull request panel opens at once and says what it is loading; the header and conversation fill in before the files and checks; requests run in two waves instead of one after another; Refresh and posts keep the content and say "Updating…"; GETs are conditional (ETag) with a bounded in-memory cache (1 MB, no body over 256 KB); a part that did not load says so instead of looking empty; a failed Refresh keeps the shown content; requires Parla 0.1.0 or newer (`min_app`), because it uses the new host progress, batch request and refresh calls

## [0.1.1](https://github.com/oscarbc96/parla/compare/client-plugin-github-v0.1.0...client-plugin-github-v0.1.1) (2026-12-10)


### Features

* **github-previewer:** use the GitHub API with device-flow sign-in ([#315](https://github.com/oscarbc96/parla/issues/315)) ([8f1e815](https://github.com/oscarbc96/parla/commit/8f1e815efbb71202d2d9571b0340ebeb750ebdbd))
* **release:** release the client and each plugin on their own, with arm64, x86_64 and universal macOS downloads ([#313](https://github.com/oscarbc96/parla/issues/313)) ([bda2c75](https://github.com/oscarbc96/parla/commit/bda2c7599ef8de7bda97b878ffccfc0deea68153))
