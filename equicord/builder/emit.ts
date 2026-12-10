// SPDX-License-Identifier: GPL-3.0-or-later
// Writes the self-contained desktop Cindercord plugin: the header (name, description, version,
// author, platform, permissions, enabled, source, builder, srchash), then a body that runs as
// `(function (phoenix) { <body> })` with no import/export, no top-level await and no globalThis
// writes:
//   "use strict";
//   var __shim = (function (phoenix) { ...minified shim prelude... })(phoenix);
//   var __mods = { "<path>": function (require, module, exports, React, ...) {...}, ... };
//   var __links = { "<path>": { "<spec>": "f<path>" | "s<shim file>" | "e" }, ... };
//   (function () { ...~1 KB CommonJS linker, starts the entry's definition... })();
// Resolution is fixed here, at build time, so the linker does no probing on the phone.

import { LOCAL_NAMES } from "../shim/locals";
import { cutText, wellFormed, type Graph } from "./graph";
import { DEFINE_LITERALS, DEFINE_STUBS, MODULE_PARAMS, wrapBody } from "./transpile";

// The minified shim prelude statement (`var __shim=...;`), put in by build.mjs (esbuild define).
declare const __CINDERCORD_PRELUDE__: string;

let table: number[] | undefined;

function crcTable(): number[] {
  if (table) return table;
  table = [];
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table.push(c >>> 0);
  }
  return table;
}

/** CRC-32 (IEEE) over the UTF-8 bytes of `parts`, as 8 lowercase hex digits. */
export function crc32Hex(parts: string[]): string {
  const t = crcTable();
  let crc = 0xffffffff;
  const byte = (b: number) => {
    crc = t[(crc ^ b) & 0xff] ^ (crc >>> 8);
  };
  for (const s of parts) {
    for (let i = 0; i < s.length; i++) {
      let c = s.charCodeAt(i);
      if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
        const d = s.charCodeAt(i + 1);
        if (d >= 0xdc00 && d <= 0xdfff) {
          c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00);
          i++;
        }
      }
      if (c < 0x80) byte(c);
      else if (c < 0x800) {
        byte(0xc0 | (c >> 6));
        byte(0x80 | (c & 0x3f));
      } else if (c < 0x10000) {
        byte(0xe0 | (c >> 12));
        byte(0x80 | ((c >> 6) & 0x3f));
        byte(0x80 | (c & 0x3f));
      } else {
        byte(0xf0 | (c >> 18));
        byte(0x80 | ((c >> 12) & 0x3f));
        byte(0x80 | ((c >> 6) & 0x3f));
        byte(0x80 | (c & 0x3f));
      }
    }
  }
  return ((crc ^ 0xffffffff) >>> 0).toString(16).padStart(8, "0");
}

/** @srchash: CRC-32 of the fetched sources sorted by path, each as `path\ntext\n`. */
export function sourceHash(g: Graph): string {
  const parts: string[] = [];
  for (const path of [...g.files.keys()].sort()) parts.push(path, "\n", g.files.get(path)!.src, "\n");
  return crc32Hex(parts);
}

/**
 * One header value: a single line with no control characters, cut to `max` UTF-16 units
 * (never inside a surrogate pair) and well formed, so the answer stays valid for serde_json.
 */
export function headerValue(v: unknown, max: number): string {
  const s = wellFormed(
    String(v ?? "")
      .replace(/[\u0000-\u001f\u007f\u2028\u2029]+/g, " ")
      .replace(/\s+/g, " ")
      .trim(),
  );
  if (s.length <= max) return s;
  return cutText(s, max - 3).trimEnd() + "...";
}

export interface HeaderFields {
  name: string;
  description: string;
  version: string;
  author: string;
  source: string;
  builder: string;
  srchash: string;
  /** The words of the `// @permissions` line (builder/permissions.ts); none is an empty line. */
  permissions: string[];
  /** `// @enabled false`: the plugin stays off until the user turns it on. */
  defaultOff: boolean;
}

/** The platform every build targets: Cindercord's desktop runtime. */
export const PLATFORM = "desktop";

export function header(h: HeaderFields): string {
  // Header::from skips a "// @key" line with an empty value, so every value is non-empty,
  // except @permissions, where an empty line rightly grants nothing.
  const name = headerValue(h.name, 120) || "Equicord plugin";
  const words = h.permissions.filter((w) => /^[a-z-]+$/.test(w));
  return [
    `// @name ${name}`,
    `// @description ${headerValue(h.description, 300) || name}`,
    `// @version ${headerValue(h.version, 60) || "unknown"}`,
    `// @author ${headerValue(h.author, 120) || "Equicord"}`,
    `// @platform ${PLATFORM}`,
    `// @permissions ${words.join(" ")}`.trimEnd(),
    ...(h.defaultOff ? ["// @enabled false"] : []),
    `// @source ${headerValue(h.source, 300)}`,
    `// @builder ${headerValue(h.builder, 60)}`,
    `// @srchash ${h.srchash}`,
  ].join("\n");
}

function linkTable(g: Graph): Record<string, Record<string, string>> {
  const out: Record<string, Record<string, string>> = {};
  for (const [path, rec] of g.files) {
    const m: Record<string, string> = {};
    for (const [spec, r] of Object.entries(rec.links)) {
      if (r.kind === "file" && g.files.has(r.path)) m[spec] = "f" + r.path;
      else if (r.kind === "shim") m[spec] = "s" + r.key;
      else if (r.kind === "empty") m[spec] = "e";
      // stub: the linker's default
    }
    if (Object.keys(m).length) out[path] = m;
  }
  return out;
}

function linker(entry: string): string {
  const literals = JSON.stringify(Object.values(DEFINE_LITERALS));
  return (
    "(function(){" +
    "var S=__shim,M=__mods,K=__links,C={},X=S.stub,E={__esModule:true,default:{}},L=S.locals,H=Object.prototype.hasOwnProperty," +
    `V=${literals}.concat(${JSON.stringify(DEFINE_STUBS)}.map(function(){return X}),[S.native],${JSON.stringify(LOCAL_NAMES)}.map(function(k){return L[k]}));` +
    "function q(f){var r=K[f]||{};return function(s){var t=H.call(r,s)?r[s]:\"x\",k=t.charAt(0),v=t.slice(1);" +
    "return k===\"f\"?ev(v):k===\"s\"?S.req(v):k===\"e\"?E:X}}" +
    "function ev(p){var m=C[p];if(m)return m.exports;var f=M[p];if(!f)throw new Error(\"missing module \"+p);" +
    "m=C[p]={exports:{}};f.apply(void 0,[q(p),m,m.exports,S.React].concat(V));F();return m.exports}" +
    // transpile.ts finishStarExports, inlined: star exports again each time a module finishes.
    "function N(){var n=0,p;for(p in C)if(C[p].__stars)n+=Object.keys(C[p].exports).length;return n}" +
    "function F(){for(var y=0;y<8;y++){var a=N();for(var p in C){var z=C[p].__stars;if(z)for(var i=0;i<z.length;i++)z[i]()}if(N()===a)break}}" +
    `S.start(ev(${JSON.stringify(entry)}));` +
    "})();"
  );
}

/** The plugin body (everything after the header). */
export function body(g: Graph): string {
  const params = MODULE_PARAMS.join(",");
  const order = [g.entry, ...[...g.files.keys()].filter((p) => p !== g.entry).sort()];
  const mods = order.map((p) => `${JSON.stringify(p)}:function(${params}){${wrapBody(g.files.get(p)!.js)}}`);
  return [
    '"use strict";',
    __CINDERCORD_PRELUDE__,
    `var __mods={\n${mods.join(",\n")}\n};`,
    `var __links=${JSON.stringify(linkTable(g))};`,
    linker(g.entry),
    "",
  ].join("\n");
}
