// SPDX-License-Identifier: GPL-3.0-or-later
// The Equicord builder for desktop Cindercord. Bundled by `node build.mjs` into one minified file
// that the runtime crate embeds (assets/equicord/builder.js) and evaluates as
//   (function (phoenix) { <this file>; return CindercordBuilder; })
// with a restricted host `phoenix` = { log, fetch, sleep? }. Contract: study/ondevice/INSTALLER-PLAN.md.
//
// build(requestJson) downloads the plugin's sources from the Equicord release on jsDelivr,
// transpiles them with sucrase, proves the graph links in a sandbox (definePlugin is recorded,
// never started), and returns one self-contained pu plugin source. It never rejects.
// cancel() makes the builds running now stop at their next step (pu calls it on a timeout).

import { probe } from "./resolve";
import { cutText, errText, fetchGraph, NetworkError, now, TooBigError, utf8Length, wellFormed } from "./graph";
import { dryRun } from "./sandbox";
import { body, header, sourceHash } from "./emit";
import { applyDefaultPolicy, scanPermissions } from "./permissions";

export const FORMAT = 1;
/**
 * Bump for a change of the output format. build.mjs appends a hash of the whole bundled builder
 * (shim prelude and linker included) to make VERSION, so any change to what a build emits gets
 * a new version, and pu offers Update, without a hand edit here.
 */
export const BASE_VERSION = "2.0.0";
declare const __CINDERCORD_VERSION__: string;
export const VERSION: string = typeof __CINDERCORD_VERSION__ === "string" ? __CINDERCORD_VERSION__ : BASE_VERSION;

type Code = "network" | "not-in-release" | "too-big" | "transpile" | "link" | "no-plugin" | "internal";

const MESSAGES: Record<Code, string> = {
  network: "Couldn't download it. Check your internet and try again.",
  "not-in-release": "Not in Equicord's latest release yet. Try again later.",
  "too-big": "This plugin is too big to build.",
  transpile: "This plugin doesn't work on Cindercord yet.",
  link: "This plugin doesn't work on Cindercord yet.",
  "no-plugin": "This plugin doesn't work on Cindercord yet.",
  internal: "Something went wrong. The Console page has the details.",
};

interface Request {
  format: number;
  plugin: string;
  dir: string;
  tag: string;
  files: string;
  cdn: string;
  meta: { name: string; description: string; authors: string[] };
  limits: { maxFiles: number; maxBytes: number; maxOutBytes: number; inFlight: number };
}

const DEFAULT_LIMITS = { maxFiles: 80, maxBytes: 2097152, maxOutBytes: 3145728, inFlight: 6 };

class Failure extends Error {
  constructor(public code: Code, public step: string, public detail: string) {
    super(detail);
  }
}

function log(level: "info" | "warn" | "error", msg: string) {
  try {
    phoenix.log[level](`[builder] ${msg}`);
  } catch { /* logging is best-effort */ }
}

function str(v: unknown, field: string, required: boolean): string {
  if (typeof v !== "string") throw new Failure("internal", "request", `request.${field} is not a string`);
  if (required && !v) throw new Failure("internal", "request", `request.${field} is empty`);
  return v;
}

function limit(v: unknown, fallback: number, max: number): number {
  return typeof v === "number" && Number.isFinite(v) && v > 0 ? Math.min(Math.floor(v), max) : fallback;
}

function parseRequest(text: unknown): Request {
  if (typeof text !== "string") throw new Failure("internal", "request", "request is not a string");
  let r: Record<string, unknown>;
  try {
    r = JSON.parse(text);
  } catch (e) {
    throw new Failure("internal", "request", `request is not JSON: ${errText(e)}`);
  }
  if (!r || typeof r !== "object") throw new Failure("internal", "request", "request is not an object");
  if (r.format !== FORMAT) throw new Failure("internal", "request", `request format ${String(r.format)}, want ${FORMAT}`);
  const dir = str(r.dir, "dir", true).replace(/^\/+|\/+$/g, "");
  const tag = str(r.tag, "tag", true);
  if (!/^[A-Za-z0-9._-]+$/.test(tag)) throw new Failure("internal", "request", `bad tag ${tag.slice(0, 40)}`);
  const cdn = str(r.cdn, "cdn", true);
  if (!/^https:\/\/[^\s?#]+$/.test(cdn)) throw new Failure("internal", "request", "request.cdn must be a plain https URL");
  const meta = (r.meta && typeof r.meta === "object" ? r.meta : {}) as Record<string, unknown>;
  const lim = (r.limits && typeof r.limits === "object" ? r.limits : {}) as Record<string, unknown>;
  return {
    format: FORMAT,
    plugin: str(r.plugin, "plugin", false),
    dir,
    tag,
    files: str(r.files, "files", false),
    cdn,
    meta: {
      name: typeof meta.name === "string" ? meta.name : "",
      description: typeof meta.description === "string" ? meta.description : "",
      authors: Array.isArray(meta.authors) ? meta.authors.filter((a): a is string => typeof a === "string" && !!a.trim()) : [],
    },
    limits: {
      maxFiles: limit(lim.maxFiles, DEFAULT_LIMITS.maxFiles, 500),
      maxBytes: limit(lim.maxBytes, DEFAULT_LIMITS.maxBytes, 16 << 20),
      maxOutBytes: limit(lim.maxOutBytes, DEFAULT_LIMITS.maxOutBytes, 16 << 20),
      inFlight: limit(lim.inFlight, DEFAULT_LIMITS.inFlight, 16),
    },
  };
}

async function download(url: string): Promise<string> {
  let res: { ok: boolean; status: number; text(): string };
  try {
    res = await phoenix.fetch(url);
  } catch (e) {
    // pu's per-file cap answers "<url>: larger than N bytes".
    if (/larger than \d+ bytes/.test(String(e))) throw new TooBigError(errText(e, 200));
    throw new NetworkError(errText(e, 200));
  }
  if (!res.ok) throw new NetworkError(`HTTP ${res.status}`);
  return res.text();
}

// Lets the host run other work between steps: with pu's phoenix.sleep, each await below ends
// the current engine turn, so no single step holds pu's engine lock for the whole build.
const sleep = (phoenix as unknown as { sleep?: (ms: number) => Promise<void> }).sleep;
const pause: (() => Promise<void>) | undefined = typeof sleep === "function" ? () => sleep(0) : undefined;

// Bumped by cancel(); a build started under an older value stops at its next step.
let epoch = 0;

/**
 * The answer as JSON that serde_json reads: every string well formed (a lone surrogate, from a
 * plugin's name or an error that quotes its source, would be written as an escape it refuses).
 */
function answer(value: unknown): string {
  return JSON.stringify(value, (_key, v) => (typeof v === "string" ? wellFormed(v) : v));
}

function fail(code: Code, step: string, detail: string): string {
  return answer({ ok: false, code, step, message: MESSAGES[code], detail: cutText(String(detail), 300) });
}

async function run(requestJson: string): Promise<string> {
  const t0 = now();
  const mine = epoch;
  const cancelled = () => epoch !== mine;
  const req = parseRequest(requestJson);
  const label = req.plugin || req.dir;
  const files = new Set(req.files.split("\n").map((l) => l.trim().replace(/^\/+/, "")).filter(Boolean));
  const probed = probe(files, req.dir);
  const entry = probed && /\.(tsx?|jsx?)$/.test(probed) ? probed : null;
  if (!entry) {
    log("warn", `${label}: no entry for ${req.dir} in ${req.tag} (${files.size} files listed)`);
    return fail("not-in-release", "resolve", `no index.ts(x) for ${req.dir} at ${req.tag}`);
  }

  const g = await fetchGraph({
    files,
    entry,
    url: (path) => req.cdn + req.tag + "/" + path,
    download,
    limits: req.limits,
    cancelled,
    pause,
  });
  if (g.failure) {
    log("warn", `${label}: ${g.failure.code} at ${g.failure.step}: ${g.failure.detail}`);
    return fail(g.failure.code, g.failure.step, g.failure.detail);
  }

  if (pause) await pause();
  if (cancelled()) return fail("internal", "cancel", "cancelled");
  const dry = await dryRun(g, { log: (m) => log("info", `${label}: ${m}`), pause });
  if (!dry.ok) {
    log("warn", `${label}: ${dry.code}: ${dry.detail}`);
    return fail(dry.code, dry.code === "link" ? "link" : "definePlugin", dry.detail);
  }

  if (pause) await pause();
  if (cancelled()) return fail("internal", "cancel", "cancelled");
  const srcHash = sourceHash(g);
  const name = req.meta.name.trim() || dry.name;
  const scan = applyDefaultPolicy(scanPermissions(g), name);
  const source =
    header({
      name,
      description: req.meta.description,
      version: req.tag,
      author: req.meta.authors.join(", "),
      source: `equicord:${req.dir}@${req.tag}`,
      builder: VERSION,
      srchash: srcHash,
      permissions: scan.permissions,
      defaultOff: scan.defaultOff,
    }) +
    "\n" +
    body(g);
  const outBytes = utf8Length(source);
  if (outBytes > req.limits.maxOutBytes) {
    log("warn", `${label}: output ${outBytes} bytes is over ${req.limits.maxOutBytes}`);
    return fail("too-big", "emit", `output is ${outBytes} bytes, limit ${req.limits.maxOutBytes}`);
  }
  const ms = {
    fetch: Math.round(g.fetchMs),
    ts: Math.round(g.tsMs),
    link: Math.round(dry.ms),
    total: Math.round(now() - t0),
  };
  log(
    "info",
    `${label} ok "${name}" files=${g.files.size} in=${g.inBytes} out=${outBytes} fetch=${ms.fetch}ms ts=${ms.ts}ms link=${ms.link}ms total=${ms.total}ms stubs=${g.stubs.length}`,
  );
  return answer({
    ok: true,
    source,
    name,
    srcHash,
    files: g.files.size,
    inBytes: g.inBytes,
    outBytes,
    ms,
    stubs: g.stubs.slice(0, 100),
    formerly: dry.formerly,
    permissions: scan.permissions,
    defaultOff: scan.defaultOff,
    reasons: scan.reasons.slice(0, 40),
  });
}

function build(requestJson: string): Promise<string> {
  return run(requestJson).catch((e) => {
    if (e instanceof Failure) {
      log("error", `${e.code} at ${e.step}: ${e.detail}`);
      return fail(e.code, e.step, e.detail);
    }
    log("error", `internal: ${errText(e, 300)}`);
    return fail("internal", "build", errText(e, 300));
  });
}

function cancel(): void {
  epoch++;
}

export const CindercordBuilder = { format: FORMAT, version: VERSION, build, cancel };
