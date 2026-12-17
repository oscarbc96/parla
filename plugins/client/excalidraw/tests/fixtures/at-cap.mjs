// Regenerates at-cap.bin: a v2 share payload whose scene JSON is just under the
// 512 KiB cap (`bun at-cap.mjs`, run in this directory). Key AAECAwQFBgcICQoLDA0ODw.
import { deflateSync } from "node:zlib";
import { webcrypto as c } from "node:crypto";
import { writeFileSync } from "node:fs";
const CAP = 512 * 1024;
const els = [];
let size = 20;
for (let i = 0; size < CAP - 400; i++) {
  const e = JSON.stringify({ type: i % 5 ? "freedraw" : "rectangle", id: "id" + i, x: i * 3 % 5000, y: (i * 7) % 3000, width: 40 + (i % 13), height: 30 + (i % 7), angle: 0, strokeColor: "#1e1e1e", backgroundColor: "transparent", strokeWidth: 2, seed: i * 31, version: 1, isDeleted: false, groupIds: [], boundElements: null, points: [[0, 0], [i % 9, 3], [5, i % 11], [9, 9]] });
  if (els.length >= 9999) break;
  els.push(e); size += e.length + 1;
}
const json = Buffer.from(`{"elements":[${els.join(",")}]}`);
console.error("json bytes", json.length, "elements", els.length);
const be = (n) => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b; };
const cat = (...cs) => Buffer.concat([be(1), ...cs.flatMap((x) => [be(x.length), x])]);
const keyBytes = Buffer.from("AAECAwQFBgcICQoLDA0ODw", "base64url");
const key = await c.subtle.importKey("raw", keyBytes, "AES-GCM", false, ["encrypt"]);
const iv = Buffer.alloc(12, 7);
const inner = deflateSync(cat(Buffer.from("null"), json));
const ct = Buffer.from(await c.subtle.encrypt({ name: "AES-GCM", iv }, key, inner));
const meta = Buffer.from('{"version":2,"compression":"pako@1","encryption":"AES-GCM"}');
writeFileSync("at-cap.bin", cat(meta, iv, ct));
