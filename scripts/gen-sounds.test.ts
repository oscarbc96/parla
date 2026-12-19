import { describe, expect, test } from "bun:test";
import { SOUNDS, loudness, render, wav } from "./gen-sounds";

const root = new URL("../", import.meta.url).pathname;
const RATE = 16000;

describe("gen-sounds", () => {
  const rendered = SOUNDS.map((s) => ({ s, pcm: render(s) }));

  test("ids and files are unique", () => {
    expect(new Set(SOUNDS.map((s) => s.id)).size).toBe(SOUNDS.length);
    expect(new Set(SOUNDS.map((s) => s.file)).size).toBe(SOUNDS.length);
  });

  test("4 to 6 notification sounds and a few ringtones", () => {
    const notify = SOUNDS.filter((s) => s.kind === "notification").length;
    expect(notify).toBeGreaterThanOrEqual(4);
    expect(notify).toBeLessThanOrEqual(6);
    expect(SOUNDS.filter((s) => s.kind === "ringtone").length).toBeGreaterThanOrEqual(3);
  });

  test("notification sounds are shorter than a second; ringtones loop in under 3.5 s", () => {
    for (const { s, pcm } of rendered) {
      const seconds = pcm.length / RATE;
      if (s.kind === "notification") expect(seconds).toBeLessThan(1);
      else expect(seconds).toBeLessThanOrEqual(3.5);
    }
  });

  test("every sound starts and ends at silence (no click, a clean loop)", () => {
    for (const { pcm } of rendered) {
      expect(Math.abs(pcm[0])).toBeLessThan(0.01);
      expect(Math.abs(pcm[pcm.length - 1])).toBeLessThan(0.01);
    }
  });

  test("loudness is normalised within 1.5 dB and peaks stay under clipping", () => {
    const levels = rendered.map(({ pcm }) => 20 * Math.log10(loudness(pcm)));
    const spread = Math.max(...levels) - Math.min(...levels);
    expect(spread).toBeLessThanOrEqual(1.5);
    for (const { pcm } of rendered) {
      expect(Math.max(...pcm.map(Math.abs))).toBeLessThanOrEqual(0.9);
    }
  });

  test("the set stays small", () => {
    const total = rendered.reduce((n, { pcm }) => n + wav(pcm).length, 0);
    expect(total).toBeLessThan(500_000);
  });

  test("the committed files are the script's output", async () => {
    for (const { s, pcm } of rendered) {
      const committed = new Uint8Array(await Bun.file(`${root}assets/sounds/${s.file}`).arrayBuffer());
      const fresh = wav(pcm);
      expect(committed.length).toBe(fresh.length);
      const a = new DataView(committed.buffer);
      const b = new DataView(fresh.buffer);
      expect(committed.subarray(0, 44)).toEqual(fresh.subarray(0, 44));
      // Sine precision may differ by one step between engines.
      for (let i = 44; i < fresh.length; i += 2) {
        expect(Math.abs(a.getInt16(i, true) - b.getInt16(i, true))).toBeLessThanOrEqual(1);
      }
    }
  });
});
