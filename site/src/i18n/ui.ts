import type { MarketingKey } from "@/lib/marketing";

/** The text of the four marketing pages, see `src/i18n/marketing/`. */
export type Marketing = Record<MarketingKey, MarketingPage>;

/** One of the four marketing pages. */
export interface MarketingPage {
  title: string;
  description: string;
  label: string;
  heading: string;
  lede: string;
  sections: {
    heading: string;
    items: { title: string; text: string; linkText?: string }[];
  }[];
}

/** Shape of the UI strings every locale provides. */
export interface Ui {
  nav: {
    main: string;
    docs: string;
    changelog: string;
    download: string;
    /** The primary button at the right of the desktop header. */
    downloadButton: string;
    github: string;
    /** Mobile menu (under 1200 px): the button's labels and the group headings. */
    openMenu: string;
    closeMenu: string;
    product: string;
    more: string;
    /** Download button in the bar and the menu; the platform labels replace it on a phone. */
    getParla: string;
    getParlaIphone: string;
    getParlaAndroid: string;
    starGithub: string;
    features: string;
    apps: string;
    providers: string;
    plugins: string;
    selfHost: string;
  };
  footer: {
    license: string;
    source: string;
    privacy: string;
    codeSigning: string;
    llms: string;
    /** Colophon line: what the site itself is built with. */
    colophon: string;
  };
  docsTitle: string;
  language: string;
  home: {
    title: string;
    description: string;
    kicker: string;
    heading: string;
    headingAccent: string;
    lede: string;
    docsButton: string;
    /** Opens the browser app on the invented workspace, at /demo/. */
    demoButton: string;
    sourceButton: string;
    /** Short status label next to the hero buttons ("In development"). */
    status: string;
    /** One line under the status label, about the first release. */
    statusText: string;
    /** Link text of `statusText`, pointing at the install guide. */
    statusLink: string;
    /** Platforms and what to do on the ones without an installer. */
    platform: string;
    /** Line under the hero screenshot. */
    heroCaption: string;
    featuresLabel: string;
    /** Heading of the feature grid. */
    featuresHeading: string;
    /**
     * Cards of the landing page grid, in the same order as `cards` in
     * `components/Home.astro` (which holds the icon and the link). A card
     * without `linkText` has no link.
     */
    features: { title: string; text: string; linkText?: string }[];
    /** Theme section: `themesTextBefore`, the `themes/` code span, then `themesTextAfter`. */
    themesLabel: string;
    themesTitle: string;
    themesTextBefore: string;
    themesTextAfter: string;
    themesLight: string;
    themesDark: string;
    themesDefault: string;
    themesPresets: string;
    themesFile: string;
    themesLink: string;
    /** The dark band: plugins, the local MCP server and the keymap. */
    extLabel: string;
    extTitle: string;
    extText: string;
    extPluginsTitle: string;
    extPluginsText: string;
    extMcpTitle: string;
    extMcpText: string;
    extKeymapTitle: string;
    extKeymapText: string;
    /** Heading of the closing card (the design's “Try Parla on your Mac.”). */
    downloadHeading: string;
    downloadText: string;
    buildButton: string;
    releasesButton: string;
    changelogButton: string;
    allDownloads: string;
    /** Alt text of the hero screenshot (a thread beside its conversation). */
    heroAlt: string;
    galleryLabel: string;
    gallery: { shot: string; title: string; text: string; alt: string }[];
    connectLabel: string;
    /** Big heading; the caps label above it says “How it connects”. */
    connectHeading: string;
    connectText: string;
    connectBullet1: string;
    connectBullet2: string;
    connectBullet3: string;
    connectSignIn: string;
    connectPrivacy: string;
    providersLabel: string;
    providersHeading: string;
    providers: { title: string; text: string; linkText: string }[];
  };
  changelog: {
    /** Visible link to the Atom feed. */
    feed: string;
    title: string;
    description: string;
    heading: string;
    /** Release notes are always English. */
    notesNote: string;
    empty: string;
    emptyText: string;
    prerelease: string;
    unreleased: {
      heading: string;
      badge: string;
      /** `{version}` is replaced by the proposed version. */
      version: string;
      note: string;
    };
    newer: string;
    older: string;
    /** BCP 47 tag used to format dates. */
    dateLocale: string;
    latestHeading: string;
    productDesktop: string;
    productWeb: string;
    productServer: string;
  };
  downloads: {
    title: string;
    description: string;
    heading: string;
    /** Line under the page heading. */
    lede: string;
    macTitle: string;
    downloadMac: string;
    /** Download buttons of the three macOS builds. */
    downloadMacArm: string;
    downloadMacIntel: string;
    downloadMacUniversal: string;
    /** Help to pick the build: which Macs are Apple silicon. */
    macArchHint: string;
    macRequirements: string;
    /** Tag next to the macOS version. */
    latest: string;
    /** Badge for the self-signed build. */
    signed: string;
    /** Label of the checksum field. */
    shaLabel: string;
    /** Copy button of the checksum field. */
    copy: string;
    /** Shown on the copy button for a moment after a copy. */
    copied: string;
    checksumLink: string;
    attestationLabel: string;
    installTitle: string;
    installStep1: { title: string; text: string };
    installStep2: { title: string; text: string };
    installStep3: { title: string; text: string };
    installStep4: { title: string; text: string };
    installLink: string;
    otherPlatformsTitle: string;
    windowsTitle: string;
    windowsRequirements: string;
    windowsHint: string;
    linuxTitle: string;
    linuxRequirements: string;
    linuxHint: string;
    /** Badge next to Windows and Linux. */
    unsigned: string;
    /** Download buttons of the Windows installers and Linux packages. */
    packageLabels: Record<import("@/lib/release").PackageKind, string>;
    noRelease: string;
    noReleaseText: string;
    releasesLink: string;
    buildTitle: string;
    buildText: string;
    buildLink: string;
    /** `{version}` is the latest version. */
    whatsNew: string;
    notesText: string;
    fullChangelog: string;
    olderTitle: string;
    tableVersion: string;
    tableDate: string;
    tableDownload: string;
    tableChecksum: string;
    allReleases: string;
    /** The Beta section: builds from every merge to main. */
    betaTitle: string;
    betaText: string;
    /** `{version}` is the newest beta. */
    betaLatest: string;
    /** Shown when no beta is published right now. */
    betaNone: string;
    betaReleasesLink: string;
    betaDocsLink: string;
    /** Betas of the server, the web app and the client plugins. */
    betaOthersTitle: string;
    betaOthersText: string;
    /** Link text to a component's pre-release page. */
    betaOthersOpen: string;
    /** Display names; a component without one (a new plugin) shows its id. */
    betaComponentNames: Record<string, string>;
    /** Says that there is no mobile beta. */
    betaMobileText: string;
    mobileTitle: string;
    mobileText: string;
    mobileLink: string;
    serverWebTitle: string;
    serverText: string;
    serverLink: string;
    webText: string;
    webLink: string;
  };
  notFound: {
    title: string;
    description: string;
    heading: string;
    text: string;
    home: string;
  };
  /** Docs version switcher and banners; only shown when snapshots exist. */
  docsVersions: {
    /** Accessible label of the version switcher. */
    label: string;
    /** Placeholder and accessible name of the version search box. */
    search: string;
    /** Shown when no version matches the search. */
    noMatch: string;
    /** Tag next to the newest release line. */
    latest: string;
    /** Accessible label of the version tag in the search dialog; `{version}` is its label. */
    searching: string;
    /** Label of the working docs. */
    unreleased: string;
    /** Banner on an old line; `{section}` is the section title, `{version}` its line (`0.2`, `v1`). */
    oldText: string;
    /** Link text of that banner, pointing at the latest version. */
    oldLink: string;
    /** Banner on the working docs of a section; `{section}` is the section title. */
    nextText: string;
    /** Link text of that banner, pointing at the latest release. */
    nextLink: string;
  };
  /** `{count}` is the compact star count. */
  starsLabel: string;
  /** Fumadocs UI strings, keyed by their English text. */
  translations: Record<string, string>;
}
