// SPDX-License-Identifier: GPL-3.0-or-later
// Downloads a plugin's module graph from the release and transpiles each file as it lands,
// fetching its imports in parallel as they are found. Shared by the builder and speedproof.

import { RAW, resolve, type Resolved } from "./resolve";
import { requireSpecs } from "./scan";
import { transpile } from "./transpile";

export interface FileRec {
  path: string;
  src: string;
  srcBytes: number;
  js: string;
  /** spec -> resolution, for every require() in the transpiled code */
  links: Record<string, Resolved>;
}

export interface GraphLimits {
  maxFiles: number;
  maxBytes: number;
  inFlight: number;
}

export interface GraphFailure {
  code: "network" | "too-big" | "transpile" | "not-in-release";
  step: string;
  detail: string;
}

export interface Graph {
  entry: string;
  files: Map<string, FileRec>;
  stubs: string[];
  inBytes: number;
  fetchMs: number;
  tsMs: number;
  failure: GraphFailure | null;
}

export const now = (): number =>
  typeof performance !== "undefined" && typeof performance.now === "function" ? performance.now() : Date.now();

export function errText(e: unknown, max = 180): string {
  let s: string;
  try {
    s = e instanceof Error ? `${e.name}: ${e.message}` : String(e);
  } catch {
    s = "an error that can't be shown as text";
  }
  return cutText(s.replace(/\s+/g, " "), max);
}

/**
 * `s` with every lone surrogate replaced by U+FFFD. pu reads the builder's answer with
 * serde_json, which refuses the `\udXXX` escape JSON.stringify writes for a lone surrogate.
 */
export function wellFormed(s: string): string {
  return s.replace(/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g, "�");
}

/** `s` cut to at most `max` UTF-16 units without splitting a surrogate pair, and well formed. */
export function cutText(s: string, max: number): string {
  let out = s;
  if (out.length > max) {
    let end = Math.max(0, max);
    const c = out.charCodeAt(end - 1);
    if (end > 0 && c >= 0xd800 && c <= 0xdbff) end--;
    out = out.slice(0, end);
  }
  return wellFormed(out);
}

export function utf8Length(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
      n += 4;
      i++;
    } else n += 3;
  }
  return n;
}

/** A download failed for a reason worth a "network" result (HTTP error, no connection). */
export class NetworkError extends Error {}

/** A download was refused for being over the host's size cap: a "too-big" result. */
export class TooBigError extends Error {}

export interface GraphOptions {
  files: Set<string>;
  entry: string;
  /** source URL for a path */
  url: (path: string) => string;
  /** resolves to the body text; throws NetworkError (or anything) on failure */
  download: (url: string) => Promise<string>;
  limits: GraphLimits;
  cancelled?: () => boolean;
  /** awaited before each transpile, so the host can run other work between files */
  pause?: () => Promise<void>;
}

export async function fetchGraph(o: GraphOptions): Promise<Graph> {
  const t0 = now();
  const g: Graph = { entry: o.entry, files: new Map(), stubs: [], inBytes: 0, fetchMs: 0, tsMs: 0, failure: null };
  const started = new Set<string>();
  const stubbed = new Set<string>();
  const jobs: Promise<void>[] = [];
  const waiting: (() => void)[] = [];
  let inFlight = 0;
  let aborted = false;

  const fail = (code: GraphFailure["code"], step: string, detail: string) => {
    if (!g.failure) g.failure = { code, step, detail: cutText(detail, 300) };
    aborted = true;
  };
  const stop = () => aborted || (o.cancelled?.() ?? false);

  async function limited<T>(job: () => Promise<T>): Promise<T> {
    if (inFlight >= o.limits.inFlight) await new Promise<void>((r) => waiting.push(r));
    inFlight++;
    try {
      return await job();
    } finally {
      inFlight--;
      waiting.shift()?.();
    }
  }

  // Fire-and-collect instead of awaiting children: Equicord has import cycles
  // (index.tsx <-> HistoryModal.tsx), and a recursive await on them would never settle.
  const load = (path: string) => {
    if (stop() || started.has(path)) return;
    if (started.size >= o.limits.maxFiles) {
      fail("too-big", "fetch", `module graph has more than ${o.limits.maxFiles} files`);
      return;
    }
    started.add(path);
    const job = (async () => {
      const src = await limited(async () => (stop() ? null : o.download(o.url(path.startsWith(RAW) ? path.slice(RAW.length) : path))));
      if (src === null || stop()) return;
      const bytes = utf8Length(src);
      g.inBytes += bytes;
      if (g.inBytes > o.limits.maxBytes) {
        fail("too-big", "fetch", `module graph is larger than ${o.limits.maxBytes} bytes`);
        return;
      }
      if (o.pause) {
        await o.pause();
        if (stop()) return;
      }
      const t = now();
      let js: string;
      try {
        js = transpile(path, src);
      } catch (e) {
        fail("transpile", "transpile", `${path}: ${errText(e, 260)}`);
        return;
      } finally {
        g.tsMs += now() - t;
      }
      const links: Record<string, Resolved> = {};
      const deps: string[] = [];
      // A text import's module is a string literal: nothing in it is a require.
      for (const spec of path.startsWith(RAW) ? [] : requireSpecs(js)) {
        if (spec in links) continue;
        const r = resolve(o.files, path, spec);
        links[spec] = r;
        if (r.kind === "file") deps.push(r.path);
        else if (r.kind === "stub") stubbed.add(r.why);
        else if (r.kind === "missing") {
          fail("not-in-release", "resolve", `${path}: ${r.why}, which the release's file list does not have`);
          return;
        }
      }
      g.files.set(path, { path, src, srcBytes: bytes, js, links });
      if (!stop()) deps.forEach(load);
    })().catch((e) => fail(e instanceof TooBigError ? "too-big" : "network", "fetch", `${path}: ${errText(e, 260)}`));
    jobs.push(job);
  };

  load(o.entry);
  // Each settled job may have queued more; wait until a pass adds nothing new. Jobs never
  // reject (each records its failure instead), and after a failure every job still in flight
  // stops at its next check, so this also drains them.
  for (let seen = 0; seen < jobs.length;) {
    const batch = jobs.slice(seen);
    seen = jobs.length;
    await Promise.all(batch);
  }
  if (!g.failure && o.cancelled?.()) fail("network", "fetch", "cancelled");
  g.stubs = [...stubbed].sort();
  g.fetchMs = Math.max(0, now() - t0 - g.tsMs); // network wait, net of the interleaved transpile time
  return g;
}
