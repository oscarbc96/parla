import type { Marketing } from "@/i18n/ui";

export const en: Marketing = {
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
            text: "Preview images in place, and play clips in the app on macOS.",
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
            text: "Pause notifications for a workspace, set a level per conversation, and mute chats so only direct mentions notify.",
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
            text: "Off by default and local only. AI tools on your computer can read the workspaces you share, and write if you allow it, after you confirm by default.",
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
            text: "Cards for Excalidraw links, whiteboards inside Parla on macOS and a /excalidraw command.",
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
            text: "PostgreSQL, object storage for files and optional encryption at rest for files and secrets.",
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
};
