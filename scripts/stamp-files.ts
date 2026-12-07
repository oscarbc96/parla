/**
 * The release input stamp files and the marker of the commits that write them,
 * in one place: the stamp scripts, scripts/release-stamps.ts, scripts/changes.ts
 * (a push that touches only these skips the heavy CI jobs) and ci.yml's queue
 * choice (checked by scripts/repo-config.test.ts) all read them from here.
 */
export const WEB_STAMP = "apps/web/inputs.sha256";
export const SERVER_STAMP = "apps/server/inputs.sha256";
export const IOS_STAMP = "apps/ios/bridge.sha256";
export const ANDROID_STAMP = "apps/android/bridge.sha256";

/** Every stamp file the stamps workflow writes. */
export const STAMP_FILES = [WEB_STAMP, SERVER_STAMP, IOS_STAMP, ANDROID_STAMP];

/** A plain sentence in every stamp commit body (not a footer, so release-please ignores it); marks the workflow's own commits. */
export const STAMP_MARKER = "Written by the stamps workflow after a push to main";
