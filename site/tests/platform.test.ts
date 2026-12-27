import { beforeAll, describe, expect, test } from "bun:test";
import { buildSite } from "./build";

const out = "dist-tests/platform";

beforeAll(async () => {
  await buildSite(out, {
    PARLA_RELEASE_FILE: "tests/fixtures/release.json",
    PARLA_CHANGELOG_FIXTURE: "tests/fixtures/no-releases.json",
    PARLA_STARS_FIXTURE: "none",
  });
}, 240_000);

const read = (file: string) => Bun.file(`${out}/${file}`).text();

/** Just enough of the DOM for the detection script. */
class El {
  parentElement: El | null = null;
  children: El[] = [];
  classes = new Set<string>();
  classList = {
    toggle: (name: string, on: boolean) => {
      if (on) this.classes.add(name);
      else this.classes.delete(name);
    },
  };
  constructor(
    public attrs: Record<string, string> = {},
    children: El[] = [],
    classes = "",
  ) {
    for (const c of classes.split(" ").filter(Boolean)) this.classes.add(c);
    for (const child of children) {
      child.parentElement = this;
      this.children.push(child);
    }
  }
  getAttribute(name: string) {
    return this.attrs[name] ?? null;
  }
  setAttribute(name: string, value: string) {
    this.attrs[name] = value;
  }
  hasAttribute(name: string) {
    return name in this.attrs;
  }
  prepend(child: El) {
    this.children.splice(this.children.indexOf(child), 1);
    this.children.unshift(child);
  }
  querySelectorAll(selector: string): El[] {
    const [, name, value] = selector.match(/^\[([\w-]+)(?:="(.*)")?\]$/)!;
    return this.children.flatMap((c) => [
      ...(name! in c.attrs && (value === undefined || c.attrs[name!] === value)
        ? [c]
        : []),
      ...c.querySelectorAll(selector),
    ]);
  }
  querySelector(selector: string) {
    return this.querySelectorAll(selector)[0] ?? null;
  }
}

function button(id: string, arch?: string) {
  const attrs: Record<string, string> = { "data-download": id };
  if (arch) Object.assign(attrs, { "data-arch": arch, "data-default": "" });
  return new El(attrs, [], "btn");
}

function section(os: string, rank: string, buttons: El[]) {
  // As the page is served: only the first block's buttons are large.
  if (rank === "primary") {
    for (const b of buttons) {
      b.classes.add("btn-lg");
      if (b.hasAttribute("data-default")) b.classes.add("btn-primary");
    }
  }
  return new El({ "data-platform": os, "data-rank": rank }, [
    new El({}, buttons),
  ]);
}

/** Runs the built page's script on a fake page, as a browser would. */
async function visit(nav: object) {
  const html = await read("downloads/index.html");
  const code = html.match(
    /<script data-platform-detect[^>]*>([\s\S]*?)<\/script>/,
  )?.[1];
  expect(code).toBeDefined();
  const list = new El({ "data-platforms": "" }, [
    section("macos", "primary", [
      button("mac-arm", "arm64"),
      button("mac-intel", "x64"),
      button("mac-universal"),
    ]),
    section("windows", "secondary", [
      button("win-x64", "x64"),
      button("win-arm", "arm64"),
    ]),
    section("linux", "secondary", [
      button("deb-x64", "x64"),
      button("deb-arm", "arm64"),
    ]),
  ]);
  new Function("document", "navigator", code!)(new El({}, [list]), nav);
  await Bun.sleep(1);
  const sections = list.children;
  return {
    order: sections.map((s) => s.attrs["data-platform"]),
    ranks: sections.map((s) => s.attrs["data-rank"]),
    /** Download buttons of the first block, in order, and the highlighted ones. */
    buttons: sections[0]!
      .querySelectorAll("[data-download]")
      .map((b) => b.attrs["data-download"]),
    primary: list
      .querySelectorAll("[data-download]")
      .filter((b) => b.classes.has("btn-primary"))
      .map((b) => b.attrs["data-download"]),
  };
}

const ua = {
  windows: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/140",
  mac: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Safari/605",
  linux: "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Firefox/140",
  linuxArm: "Mozilla/5.0 (X11; Linux aarch64; rv:140.0) Firefox/140",
  android: "Mozilla/5.0 (Linux; Android 16; Pixel 9) Chrome/140 Mobile",
  iphone: "Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) Safari/605",
};

const data = (platform: string, architecture: string) => ({
  platform,
  getHighEntropyValues: async () => ({ architecture, bitness: "64" }),
});

describe("downloads page platform blocks", () => {
  test("without JavaScript macOS is first and primary, in every locale", async () => {
    for (const prefix of ["", "es/", "ca/"]) {
      const html = await read(`${prefix}downloads/index.html`);
      const blocks = [
        ...html.matchAll(/data-platform="(\w+)" data-rank="(\w+)"/g),
      ].map((m) => `${m[1]}:${m[2]}`);
      expect(blocks).toEqual([
        "macos:primary",
        "windows:secondary",
        "linux:secondary",
      ]);
    }
  });

  test("puts the visitor's platform first", async () => {
    const windows = await visit({ userAgent: ua.windows });
    expect(windows.order).toEqual(["windows", "macos", "linux"]);
    expect(windows.ranks).toEqual(["primary", "secondary", "secondary"]);
    expect(windows.primary).toEqual(["win-x64", "win-arm"]);

    const linux = await visit({ userAgent: ua.linux });
    expect(linux.order).toEqual(["linux", "macos", "windows"]);
    expect(linux.primary).toEqual(["deb-x64"]);

    const mac = await visit({ userAgent: ua.mac });
    expect(mac.order).toEqual(["macos", "windows", "linux"]);
    expect(mac.primary).toEqual(["mac-arm", "mac-intel"]);
  });

  test("highlights the visitor's architecture when the browser tells", async () => {
    const linux = await visit({ userAgent: ua.linuxArm });
    expect(linux.buttons).toEqual(["deb-arm", "deb-x64"]);
    expect(linux.primary).toEqual(["deb-arm"]);

    const windows = await visit({
      userAgent: ua.windows,
      userAgentData: data("Windows", "arm"),
    });
    expect(windows.buttons).toEqual(["win-arm", "win-x64"]);
    expect(windows.primary).toEqual(["win-arm"]);

    const mac = await visit({
      userAgent: ua.mac,
      userAgentData: data("macOS", "x86"),
    });
    expect(mac.buttons).toEqual(["mac-intel", "mac-arm", "mac-universal"]);
    expect(mac.primary).toEqual(["mac-intel"]);
  });

  test("leaves phones and unknown systems on the default", async () => {
    for (const userAgent of [ua.android, ua.iphone, "curl/8"]) {
      const page = await visit({ userAgent });
      expect(page.order).toEqual(["macos", "windows", "linux"]);
      expect(page.primary).toEqual(["mac-arm", "mac-intel"]);
    }
  });
});
