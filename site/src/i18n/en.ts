import type { Ui } from "@/i18n/ui";

export const en: Ui = {
  nav: {
    main: "Main",
    docs: "Docs",
    changelog: "Changelog",
    download: "Downloads",
    github: "GitHub",
    openMenu: "Open menu",
    closeMenu: "Close menu",
    product: "Product",
    more: "More",
    getParla: "Get Parla",
    getParlaIphone: "Get Parla for iPhone",
    getParlaAndroid: "Get Parla for Android",
    starGithub: "Star us on GitHub",
    downloadButton: "Download",
    features: "Features",
    apps: "Apps",
    providers: "Providers",
    plugins: "Plugins",
    selfHost: "Self-host",
  },
  footer: {
    license: "Parla is open source under MPL-2.0.",
    source: "Source on GitHub",
    privacy: "Privacy",
    codeSigning: "Code signing policy",
    llms: "llms.txt",
    colophon: "This site is built with Astro and Fumadocs.",
  },
  docsTitle: "Documentation",
  language: "Language",
  home: {
    title: "Parla: a fast, native desktop chat client",
    description:
      "Free, open-source desktop chat client that works with Slack and with Parla Server. Low memory, many workspaces, keyboard first and a local MCP server.",
    kicker: "Open-source desktop chat",
    heading: "Your team's chat.",
    headingAccent: "Slack or your own server.",
    lede: "Parla is a fast, native desktop client written in Rust and rendered natively, with no resident webview and no JavaScript runtime. It works with Slack and with Parla Server, which you can host yourself. Every workspace stays signed in and everything works from the keyboard.",
    docsButton: "Docs",
    sourceButton: "Source on GitHub",
    status: "In development",
    statusText: "macOS, Windows and Linux builds on GitHub Releases.",
    statusLink: "Build it from source",
    platform:
      "macOS 14 or later (Apple silicon and Intel), Windows (x64 and ARM64) and Linux (x86_64 and arm64).",
    heroCaption:
      "A thread open beside its conversation, with the sidebar on the left.",
    featuresLabel: "What Parla aims to do",
    featuresHeading: "Built for people who live in chat.",
    features: [
      {
        title: "Native speed",
        text: "GPUI draws on the GPU. Messages, switching and search never wait on a browser engine.",
        linkText: "Install Parla",
      },
      {
        title: "Low memory",
        text: "One process, one UI thread and an encrypted local cache whose size you set.",
        linkText: "Offline and cache",
      },
      {
        title: "Many workspaces",
        text: "Every workspace stays signed in at once, with a switcher, per workspace badges and one unified unreads view.",
        linkText: "Workspaces and the sidebar",
      },
      {
        title: "Keyboard first",
        text: "Quick switcher, command palette, jump to unread and a JSONC keymap where every action has a stable name.",
        linkText: "Settings and keymap",
      },
      {
        title: "Live calls",
        text: "Live calls show in the sidebar and a call bar. An incoming call rings with join and decline.",
        linkText: "Calls in chat",
      },
      {
        title: "Files and previews",
        text: "Images and video preview in place, PDFs show the preview image the service supplies, uploads are capped at 1 GB, and clips open in the app.",
        linkText: "Files and clips",
      },
      {
        title: "Quiet notifications",
        text: "Pause everything, set a level per conversation and keep muted chats silent. A notification says who and where.",
        linkText: "Notification rules",
      },
      {
        title: "Local MCP server",
        text: "AI agents on the same machine read your sessions and write only with confirmation. Off by default and local only.",
      },
      {
        title: "Open source",
        text: "MPL-2.0, a single repository. Builds for macOS, Windows and Linux are on GitHub Releases. The plugin SDK is Apache-2.0 OR MIT.",
        linkText: "Read the source",
      },
    ],
    downloadHeading: "Try Parla on your computer.",
    downloadText:
      "Builds for macOS, Windows and Linux are on GitHub Releases. You can also build it from source.",
    themesLabel: "Personalise it",
    themesTitle: "Your colours, in a file you can share.",
    themesTextBefore:
      "Themes are JSON files in the same general shape as Zed themes. Drop one in ",
    themesTextAfter:
      " and it hot reloads. Override a single token or a whole palette, then send the file to your team.",
    themesLight: "Parla Light",
    themesDark: "Parla Dark",
    themesDefault: "Default",
    themesPresets: "Accent presets",
    themesFile: "themes/priya.json",
    themesLink: "Appearance in the docs",
    extLabel: "Extend it",
    extTitle: "Extend it without giving away your session.",
    extText:
      "Plugins run as sandboxed WebAssembly with the capabilities they declare, and never see your session token. A local MCP server lets AI agents on this machine read, and write only after you confirm.",
    extPluginsTitle: "Plugins",
    extPluginsText:
      "Official plugins add GIF search, link previews for GitHub, Linear, Jira and Notion, and Excalidraw whiteboards. Install them from Settings. SDK under Apache-2.0 OR MIT.",
    extMcpTitle: "Local MCP server",
    extMcpText:
      "Off by default and local only. Every write is confirmed by default and recorded in an audit log.",
    extKeymapTitle: "Keymap",
    extKeymapText:
      "A JSONC keymap where every action has a stable name, so plugins and people bind the same things.",
    buildButton: "Build from source",
    releasesButton: "GitHub Releases",
    changelogButton: "Changelog",
    allDownloads: "All download options",
    heroAlt:
      "A thread open beside its conversation in Parla: the root message and two replies, with the sidebar on the left.",
    galleryLabel: "Parla at a glance",
    gallery: [
      {
        shot: "search",
        title: "Search that stays in the conversation",
        text: "Press cmd-shift-f to search the messages stored on this device, then the provider. Filters such as in:, from: and has: work as words.",
        alt: "The search panel next to a conversation: results for 'cache' with the matching words highlighted.",
      },
      {
        shot: "switcher",
        title: "Jump anywhere from the keyboard",
        text: "The quick switcher finds a conversation in any signed-in workspace as you type.",
        alt: "The quick switcher open over a conversation, listing channels that match 'gen' in two workspaces.",
      },
      {
        shot: "live-call",
        title: "Live calls at a glance",
        text: "A green dot in the sidebar, a bar with who is in it and a Join button, and cards in the timeline.",
        alt: "A conversation with a live call: a green dot in the sidebar, a bar with the people in it and a Join button, and call cards in the timeline.",
      },
    ],
    connectLabel: "How it connects",
    connectHeading: "Direct to the service you use.",
    connectText:
      "For Slack, Parla signs in with the token and cookie from your own web session and talks to Slack directly. There is no Slack app to create and no server run by the project. This is an unofficial approach with real risks, so read the sign-in guide first. With Parla Server, Parla talks to the server you or your organisation run.",
    connectBullet1: "Encrypted local store, a cache whose size you set",
    connectBullet2: "Credentials in the system keychain",
    connectBullet3: "MPL-2.0, one repository, releases on GitHub",
    connectSignIn: "Read the sign-in guide",
    connectPrivacy: "Privacy notes",
    providersLabel: "Providers",
    providersHeading: "Two services today.",
    providers: [
      {
        title: "Slack",
        text: "Sign in with your own web session. Parla is not made or supported by Slack.",
        linkText: "Sign-in guide",
      },
      {
        title: "Parla Server",
        text: "A chat server you host yourself. Sign in on your server's own pages.",
        linkText: "Self-host",
      },
    ],
  },
  marketing: {
    features: {
      title: "Features | Parla",
      description:
        "What Parla does today: messages, search, offline cache, notifications, calls, themes and local AI tools.",
      label: "Features",
      heading: "What Parla does today.",
      lede: "The desktop app. Each card links to the page of the docs that describes it.",
      sections: [
        {
          heading: "Messages",
          items: [
            {
              title: "Threads and reactions",
              text: "Reply in a thread, react, mention people and forward messages.",
              linkText: "Messaging",
            },
            {
              title: "Search",
              text: "Search the messages stored on your computer, then the service, with filters such as in:, from: and has:.",
              linkText: "Search",
            },
            {
              title: "Send later and reminders",
              text: "Schedule a message for later and set reminders on messages.",
              linkText: "Scheduled and reminders",
            },
            {
              title: "Files and previews",
              text: "Images and video preview in place, and clips open in the app.",
              linkText: "Files and clips",
            },
          ],
        },
        {
          heading: "Everyday use",
          items: [
            {
              title: "Many workspaces",
              text: "Every signed-in workspace stays connected, with its own badge and a combined list of unreads.",
              linkText: "Workspaces",
            },
            {
              title: "Works offline",
              text: "Messages are cached encrypted on your computer. Drafts are kept and messages sent offline wait in an outbox.",
              linkText: "Offline and cache",
            },
            {
              title: "Quiet notifications",
              text: "Pause everything, set a level per conversation and keep muted chats silent.",
              linkText: "Notifications",
            },
            {
              title: "Keyboard first",
              text: "Quick switcher, command palette and a JSON keymap with stable action names.",
              linkText: "Keymap",
            },
            {
              title: "Themes",
              text: "JSON themes that reload as you edit. Override one colour or a whole palette.",
              linkText: "Appearance",
            },
          ],
        },
        {
          heading: "Calls and AI",
          items: [
            {
              title: "Live calls",
              text: "Live calls show in the sidebar and a call bar. An incoming call rings with join and decline.",
              linkText: "Calls",
            },
            {
              title: "AI, when you turn it on",
              text: "Catch-up, summaries and Ask use a model on your computer, or a cloud provider once you opt in. Parla runs no AI service.",
              linkText: "AI",
            },
            {
              title: "Local MCP server",
              text: "Off by default and local only. AI tools on your computer can read your sessions, and write after you confirm.",
              linkText: "AI and MCP",
            },
          ],
        },
      ],
    },
    apps: {
      title: "Apps | Parla",
      description:
        "Where Parla runs today: macOS, Windows and Linux releases, a browser app preview for Parla Server, and phone apps in early development.",
      label: "Apps",
      heading: "Where Parla runs.",
      lede: "Desktop apps are released. The browser app is a preview. Phone apps are not released.",
      sections: [
        {
          heading: "Desktop",
          items: [
            {
              title: "macOS",
              text: "macOS 14 or later, Apple silicon and Intel. The builds are self-signed.",
              linkText: "Download",
            },
            {
              title: "Windows",
              text: "A setup.exe installer for x64 and ARM64. Not signed, so SmartScreen warns on the first run.",
              linkText: "Download",
            },
            {
              title: "Linux",
              text: "A .deb package and an AppImage for x86_64 and arm64. Not signed.",
              linkText: "Download",
            },
          ],
        },
        {
          heading: "Browser",
          items: [
            {
              title: "Web app (preview)",
              text: "Served by a Parla Server that you or your organisation run. Sign in, read channels, send messages and search.",
              linkText: "Web app docs",
            },
          ],
        },
        {
          heading: "Phones, not released",
          items: [
            {
              title: "iOS",
              text: "No App Store or TestFlight listing. The app is in early development and you build it from source.",
              linkText: "iOS docs",
            },
            {
              title: "Android",
              text: "No Google Play listing, and releases carry no APK. The app is in early development and you build it from source.",
              linkText: "Android docs",
            },
          ],
        },
      ],
    },
    plugins: {
      title: "Client plugins | Parla",
      description:
        "Official Parla plugins for GIFs, link previews and whiteboards, how the sandbox works, and how to write your own.",
      label: "Plugins",
      heading: "Add what you need.",
      lede: "Plugins are separate downloads. Parla installs one only when you ask for it.",
      sections: [
        {
          heading: "Official plugins",
          items: [
            {
              title: "GIPHY and KLIPY",
              text: "GIF search in the composer.",
              linkText: "GIF search",
            },
            {
              title: "GitHub",
              text: "Link previews for pull requests, issues, commits, files, workflow runs and gists.",
              linkText: "GitHub previews",
            },
            {
              title: "Linear",
              text: "Link previews for issues, projects and cycles.",
              linkText: "Linear previews",
            },
            {
              title: "Jira",
              text: "Link previews for Jira Cloud issues, with comments, moves and new issues.",
              linkText: "Jira previews",
            },
            {
              title: "Notion",
              text: "Link previews for pages and database rows, with comments and new rows.",
              linkText: "Notion previews",
            },
            {
              title: "Excalidraw",
              text: "Cards for Excalidraw links, whiteboards inside Parla and a /excalidraw command.",
              linkText: "Excalidraw",
            },
          ],
        },
        {
          heading: "Sandboxed",
          items: [
            {
              title: "WebAssembly with limits",
              text: "Each plugin runs in a sandbox with a memory and time limit. If it fails, Parla keeps running.",
              linkText: "How plugins work",
            },
            {
              title: "Permissions you can read",
              text: "The install dialog lists every permission first. There is no third-party registry yet; you can install a plugin from a file.",
              linkText: "Install and manage",
            },
          ],
        },
        {
          heading: "Build one",
          items: [
            {
              title: "Rust SDK",
              text: "The plugin API and SDK are Apache-2.0 OR MIT.",
              linkText: "Writing plugins",
            },
          ],
        },
      ],
    },
    selfHost: {
      title: "Self-host | Parla",
      description:
        "Parla Server is a chat server you run yourself, with the Parla apps as its clients.",
      label: "Self-host",
      heading: "Run your own chat server.",
      lede: "Parla Server keeps workspaces, channels, messages, files and calls in one process on your machine, with SQLite by default or PostgreSQL. It is source-available under the Elastic License 2.0.",
      sections: [
        {
          heading: "Get it",
          items: [
            {
              title: "Linux binaries",
              text: "Releases carry x86_64 and aarch64 archives with the browser app and the guest call page built in.",
              linkText: "Server releases",
            },
            {
              title: "From source",
              text: "Build it with the Rust toolchain.",
              linkText: "Install guide",
            },
          ],
        },
        {
          heading: "What it does",
          items: [
            {
              title: "Team chat",
              text: "Workspaces, channels, direct messages, threads, files and apps. The desktop app connects to it.",
              linkText: "Server docs",
            },
            {
              title: "Sign-in",
              text: "Passwords with second factors, and passkeys.",
              linkText: "Sign-in",
            },
            {
              title: "Calls",
              text: "A built-in media relay with guest links. Calls through the relay are end-to-end encrypted.",
              linkText: "Calls",
            },
            {
              title: "Storage",
              text: "PostgreSQL, object storage for files and encryption at rest.",
              linkText: "Storage",
            },
            {
              title: "Import and export",
              text: "An archive format and an importer for a generic chat export.",
              linkText: "Import and export",
            },
          ],
        },
        {
          heading: "Open protocol",
          items: [
            {
              title: "Write your own client or server",
              text: "The wire protocol is published.",
              linkText: "Protocol",
            },
          ],
        },
      ],
    },
  },
  changelog: {
    title: "Changelog | Parla",
    description:
      "Release notes for every published version of Parla, from GitHub Releases.",
    heading: "What's new in Parla.",
    notesNote: "Release notes are published in English on GitHub Releases.",
    empty: "No releases yet",
    emptyText:
      "Nothing has been published yet. Releases will appear here as soon as the first one ships.",
    prerelease: "Pre-release",
    unreleased: {
      heading: "Unreleased",
      badge: "Not released yet",
      version: "Proposed version {version}",
      note: "These changes are on the main branch and are not in a release yet. They may change before the next version ships.",
    },
    newer: "Newer",
    older: "Older",
    dateLocale: "en-US",
    latestHeading: "Latest releases",
    productDesktop: "Desktop",
    productWeb: "Web app",
    productServer: "Server",
  },
  downloads: {
    title: "Downloads | Parla",
    description:
      "Download Parla for macOS, Windows or Linux, or build it from source.",
    heading: "Downloads",
    lede: "Download Parla for macOS, Windows or Linux, or build it from source.",
    macTitle: "macOS",
    downloadMac: "Download for macOS",
    downloadMacArm: "Download for Apple silicon",
    downloadMacIntel: "Download for Intel",
    downloadMacUniversal: "Download universal",
    macArchHint:
      "Apple silicon is every Mac with an M-series chip; check Apple menu, About This Mac. The universal build runs on both.",
    macRequirements: "macOS 14 or later, Apple silicon and Intel",
    latest: "Latest",
    signed: "Self-signed",
    shaLabel: "SHA-256",
    copy: "Copy",
    copied: "Copied",
    checksumLink: "Checksum (SHA256SUMS)",
    attestationLabel: "Verify the download",
    installTitle: "Install on macOS",
    installStep1: {
      title: "Open the .dmg",
      text: "Drag Parla to Applications.",
    },
    installStep2: {
      title: "Launch Parla",
      text: "It checks for updates itself; you can turn that off in settings.",
    },
    installStep3: {
      title: "Allow the first launch",
      text: "macOS blocks it once. On macOS 15 or later, use System Settings, Privacy & Security, Open Anyway. On macOS 14, Control-click Parla and choose Open.",
    },
    installStep4: {
      title: "Sign in",
      text: "Read the sign-in guide first: Parla uses your own web session.",
    },
    installLink: "Install guide",
    otherPlatformsTitle: "Windows and Linux",
    windowsTitle: "Windows",
    windowsRequirements: "x64 and ARM64",
    windowsHint:
      "The installer is not code-signed, so Windows SmartScreen warns on the first run: click More info, then Run anyway.",
    linuxTitle: "Linux",
    linuxRequirements: "glibc 2.39 or newer, x86_64 and arm64",
    linuxHint:
      "Use the .deb on Debian and Ubuntu, the AppImage elsewhere. These builds are not code-signed.",
    unsigned: "Not code-signed",
    packageLabels: {
      windowsX64: "Windows (x64)",
      windowsArm64: "Windows (ARM64)",
      debX64: "Linux .deb (x86_64)",
      debArm64: "Linux .deb (arm64)",
      appImageX64: "Linux AppImage (x86_64)",
      appImageArm64: "Linux AppImage (arm64)",
    },
    noRelease: "Nothing published yet",
    noReleaseText: "Nothing has been published on GitHub Releases yet.",
    releasesLink: "GitHub Releases",
    buildTitle: "Build from source",
    buildText:
      "You can build and run Parla yourself with mise and the Rust toolchain.",
    buildLink: "Install guide",
    whatsNew: "What's new in {version}",
    notesText: "Release notes come from GitHub Releases, in English.",
    fullChangelog: "Full changelog",
    olderTitle: "Older versions",
    tableVersion: "Version",
    tableDate: "Date",
    tableDownload: "Download",
    tableChecksum: "Checksum",
    allReleases: "All releases on GitHub",
    betaTitle: "Beta",
    betaText:
      "Betas are built from every merge to main and published as GitHub pre-releases. They may break, and only the latest few are kept. Parla offers them in-app only when you choose the Beta update channel.",
    betaLatest: "Latest beta: {version}",
    betaNone: "No beta is published right now.",
    betaReleasesLink: "Beta releases on GitHub",
    betaDocsLink: "How to join the beta channel",
    betaOthersTitle: "Other components",
    betaOthersText:
      "Server, web app, Android and plugin betas are GitHub pre-releases too, built only when that component changed. Plugin betas are not in the plugin index: install them by hand from the pre-release.",
    betaOthersOpen: "Pre-release",
    betaComponentNames: {
      server: "Server",
      web: "Web app",
      android: "Android",
      linear: "Linear plugin",
      notion: "Notion plugin",
      github: "GitHub plugin",
      giphy: "GIPHY plugin",
      klipy: "KLIPY plugin",
    },
    betaMobileText:
      "Android betas also go to the Play beta track. iOS betas go to TestFlight only.",
    mobileTitle: "Phones",
    mobileText:
      "The iOS and Android apps are not released: there is no store listing and no installable package. You can build them from source.",
    mobileLink: "Mobile docs",
    serverWebTitle: "Server and web app",
    serverText:
      "Parla Server releases carry Linux archives for x86_64 and aarch64, with the web app built in.",
    serverLink: "Server releases",
    webText:
      "The web app is also released on its own, as an archive to build into a server.",
    webLink: "Web app releases",
  },
  notFound: {
    title: "Page not found | Parla",
    description:
      "This page does not exist. Go back to the Parla home page or the docs.",
    heading: "Page not found",
    text: "The page you asked for does not exist or has moved.",
    home: "Back to the home page",
  },
  docsVersions: {
    label: "Documentation version",
    search: "Search versions",
    noMatch: "No matching versions",
    latest: "latest",
    unreleased: "Unreleased",
    searching: "Searching {version}",
    oldText: "These docs are for {section} {version}.",
    oldLink: "See the latest version.",
    nextText: "These docs describe unreleased {section} changes.",
    nextLink: "See the latest release.",
  },
  starsLabel: "GitHub, {count} stars",
  translations: {},
};
