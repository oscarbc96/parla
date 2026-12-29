import { describe, expect, test } from "bun:test";
import { foreignRequests } from "./web-demo-lib";

describe("demo page requests", () => {
  const base = "http://127.0.0.1:1234/demo/";

  test("its own files and in-page data are fine", () => {
    expect(foreignRequests([base, `${base}assets/a.wasm`, "data:,", "blob:x"], base)).toEqual([]);
  });

  test("another host or another path of the same host is not", () => {
    const urls = ["https://slack.example/api", "http://127.0.0.1:1234/favicon.ico"];
    expect(foreignRequests(urls, base)).toEqual(urls);
  });
});
