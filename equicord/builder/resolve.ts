// SPDX-License-Identifier: GPL-3.0-or-later
// Import resolution for Equicord source, shared by the on-phone builder and the speedproof
// demo: relative paths, @plugins/@equicordplugins, the pure @utils/css and the const enums of
// @vencord/discord-types/enums go to real source in the release's file list; Equicord's aliases
// go to the shim modules (shim/aliases.mjs, the same table build.mjs uses); CSS is an empty
// module; `file://x` imports are the file's text (Equicord inlines it at build time);
// everything else is the catch-all stub.

import { BARE, CSS_RE, EXACT, EXTS, STUB_ROOTS, UTIL_SUBPATH } from "../shim/aliases.mjs";

export type Resolved =
  // A text import's path starts with RAW: the module is the file's text, not its code.
  | { kind: "file"; path: string }
  | { kind: "shim"; key: string }
  | { kind: "empty" }
  | { kind: "stub"; why: string }
  // The plugin's own source (a relative, file:// or @plugins import) that the release's file
  // list does not have: the list is cut short or out of date, and the build must not pass.
  | { kind: "missing"; why: string };

const INDEXES = EXTS.map((e: string) => "/index" + e);
const MODULE_FILE = /\.(tsx?|jsx?|json)$/;

/** Graph key prefix of a `file://` import: the module exports the file's text. */
export const RAW = "raw:";

// @utils modules that are pure source (no DOM or webpack at load), linked like plugin code.
const REAL_UTILS: Record<string, string> = {
  "@utils/css": "src/utils/css",
  "@utils/lazy": "src/utils/lazy",
  "@utils/Queue": "src/utils/Queue",
  // Pure components: SVG icons and layout boxes, drawn by the shim's render walker.
  "@components/Icons": "src/components/Icons",
  "@components/Heart": "src/components/Heart",
  "@components/Flex": "src/components/Flex",
  "@components/Grid": "src/components/Grid",
};
const ENUMS = /^@vencord\/discord-types\/enums(\/[A-Za-z0-9_-]+)?$/;

export function dirname(p: string): string {
  const i = p.lastIndexOf("/");
  return i < 0 ? "" : p.slice(0, i);
}

export function normalize(p: string): string {
  const out: string[] = [];
  for (const part of p.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") out.pop();
    else out.push(part);
  }
  return out.join("/");
}

/** The module file `base` names: itself, base + extension, or base/index + extension. */
export function probe(files: Set<string>, base: string): string | null {
  if (files.has(base) && MODULE_FILE.test(base)) return base;
  for (const e of EXTS) if (files.has(base + e)) return base + e;
  for (const e of INDEXES) if (files.has(base + e)) return base + e;
  return null;
}

/** The file a module-file resolution names: CSS found by extension is an empty module. */
function found(p: string | null, spec: string): Resolved {
  if (!p) return { kind: "missing", why: `missing ${spec}` };
  return CSS_RE.test(p) ? { kind: "empty" } : { kind: "file", path: p };
}

export function resolve(files: Set<string>, from: string, spec: string): Resolved {
  if (spec.startsWith("file://")) {
    const rel = spec.slice("file://".length).replace(/\?.*$/, "");
    const p = normalize(dirname(from.startsWith(RAW) ? from.slice(RAW.length) : from) + "/" + rel);
    return files.has(p) ? { kind: "file", path: RAW + p } : { kind: "missing", why: `missing ${spec}` };
  }
  if (CSS_RE.test(spec)) return { kind: "empty" };
  if (spec.startsWith(".")) {
    return found(probe(files, normalize(dirname(from) + "/" + spec.replace(/\?.*$/, ""))), spec);
  }
  if (REAL_UTILS[spec]) {
    const p = probe(files, REAL_UTILS[spec]);
    if (p) return { kind: "file", path: p };
  }
  const en = ENUMS.exec(spec);
  if (en) {
    const p = probe(files, `packages/discord-types/enums${en[1] ?? ""}`);
    if (p) return { kind: "file", path: p };
  }
  // build.mjs stubs these; here cross-plugin imports are real source, so a plugin that imports
  // a sibling plugin links against the actual code.
  const m = /^@(plugins|equicordplugins)\/(.+)$/.exec(spec);
  if (m) {
    const p = probe(files, `src/${m[1]}/${m[2]}`);
    return p ? { kind: "file", path: p } : { kind: "missing", why: `missing ${spec}` };
  }
  const exact = (EXACT as Record<string, string>)[spec] ?? (BARE as Record<string, string>)[spec];
  if (exact) return { kind: "shim", key: exact };
  if (UTIL_SUBPATH.test(spec)) return { kind: "shim", key: "util.ts" };
  if (STUB_ROOTS.test(spec)) return { kind: "stub", why: spec };
  // Other npm packages, node:*, electron and discord-types: no source on the phone.
  return { kind: "stub", why: spec };
}
