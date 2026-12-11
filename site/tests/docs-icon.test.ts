import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { docsIcon } from "@/lib/docs-icon";

describe("docs icon resolver", () => {
  test("maps a lucide icon name to its svg", () => {
    for (const [name, cls] of [
      ["Server", "lucide-server"],
      ["Network", "lucide-network"],
    ]) {
      const icon = docsIcon(name);
      expect(icon).toBeDefined();
      const html = renderToStaticMarkup(icon);
      expect(html).toStartWith("<svg");
      expect(html).toContain(cls);
      expect(html).not.toContain(`>${name}<`);
    }
  });

  test("ignores missing and unknown names", () => {
    expect(docsIcon(undefined)).toBeUndefined();
    expect(docsIcon("")).toBeUndefined();
    expect(docsIcon("NoSuchIcon")).toBeUndefined();
    expect(docsIcon("toString")).toBeUndefined();
  });
});
