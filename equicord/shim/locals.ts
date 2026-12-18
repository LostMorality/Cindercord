// SPDX-License-Identifier: GPL-3.0-or-later
// Web globals for code built on the phone (and for the on-phone builder itself), bound to the
// `phoenix` of the plugin they are bundled into. Nothing here writes globalThis: pu runs every
// plugin in one shared context, so a global would carry the first plugin's `phoenix` into all
// the others. The prelude hands these to each module as function parameters instead, and
// esbuild's `inject` points free references inside the shim, the builder and the esbuild-built
// drawer plugins at them.

// fetch -> phoenix.fetch, shaped like the web Response plugins expect.
export async function fetch(url: string, init?: unknown) {
  // An AbortSignal (init.signal) rejects the call as a browser's fetch does. pu cannot cancel a
  // request it already sent, so an abort only stops the plugin waiting for the answer.
  const signal = init && typeof init === "object" ? (init as { signal?: unknown }).signal : undefined;
  const abortable = signal instanceof AbortSignalLocal ? signal : null;
  abortable?.throwIfAborted();
  // pu's Rust side takes a *missing* init but rejects an explicit `undefined`.
  // Desktop Phoenix has no binary bodies yet: `bytes` is only there on a build that adds it.
  const request: Promise<Phoenix.FetchResponse & { bytes?: () => ArrayBuffer }> = init && typeof init === "object"
    ? phoenix.fetch(String(url), init as never)
    : phoenix.fetch(String(url));
  const res = abortable ? await abortable.race(request) : await request;
  return {
    ok: res.ok,
    status: res.status,
    url: String(url),
    headers: { get: () => null, has: () => false },
    text: async () => res.text(),
    json: async () => res.json(),
    // text() is already UTF-8 decoded (bad bytes replaced), so bytes can only come from pu.
    async arrayBuffer(): Promise<ArrayBuffer> {
      if (typeof res.bytes !== "function") throw new TypeError("binary downloads are not supported by this Phoenix build");
      return res.bytes!();
    },
    async bytes(): Promise<Uint8Array> {
      if (typeof res.bytes !== "function") throw new TypeError("binary downloads are not supported by this Phoenix build");
      return new Uint8Array(res.bytes!());
    },
  };
}

// console -> phoenix.log (logcat, tagged with this plugin's name by pu).
export const console = {
  log: (...a: unknown[]) => phoenix.log.info(...a),
  info: (...a: unknown[]) => phoenix.log.info(...a),
  warn: (...a: unknown[]) => phoenix.log.warn(...a),
  error: (...a: unknown[]) => phoenix.log.error(...a),
  debug: (...a: unknown[]) => phoenix.log.debug(...a),
  trace: (...a: unknown[]) => phoenix.log.debug(...a),
  group: () => {},
  groupEnd: () => {},
  time: () => {},
  timeEnd: () => {},
};

// ---------------------------------------------------------------------------
// Timers. With phoenix.sleep (pu resolves it on a worker thread) delayed timers are real.
// pu lets a plugin have at most 64 sleeps waiting and cannot cancel one, so timers do not get a
// sleep each: they wait in one queue ordered by due time, and the queue keeps a sleep running
// only for its earliest timer (older sleeps still out count too). clearTimeout takes the timer
// out of the queue, so a debounce (clear + set on every event) holds one sleep, not one per
// event. When pu refuses a sleep, the queue tries again when a sleep it already has wakes (or
// the next timer is set), so a timer runs late, never early, and is never dropped.
// Without sleep, every timer runs on the microtask queue, which turns a polling loop into an
// engine freeze; so the fallback caps how many timers may fire per second of wall time and
// drops the rest (logged once). Zero-delay timers use the microtask queue, but with sleep only
// ZERO_BURST of them in a row: past that one goes through sleep(0), which ends the engine turn,
// so a `const t = () => setTimeout(t, 0)` loop can no longer keep pu's job queue full for good.

const FALLBACK_CAP = 2000; // fallback timers per second before new ones are dropped
const MIN_INTERVAL = 10; // ms, floor for setInterval with phoenix.sleep
const MAX_DELAY = 600000; // phoenix.sleep clamps to this; longer delays sleep in steps
const ZERO_BURST = 1000; // zero-delay timers in a row before one waits for the host's turn
const SLACK = 2; // ms; a sleep that wakes this close to a due time counts as on time

interface Queued {
  due: number;
  seq: number;
  run: () => void;
}

const timerState = {
  next: 1,
  seq: 1,
  live: new Set<number>(),
  disposed: false,
  hooked: false,
  windowStart: 0,
  windowCount: 0,
  droppedLogged: false,
  refusedLogged: false,
  sleepBroken: false,
  // Zero-delay timers since the last sleep resolved (the last host turn this plugin saw).
  zeroBurst: 0,
  pumping: false,
};

// Timers waiting for their due time, earliest first (ties in the order they were set).
const queue: Queued[] = [];
// Wake times of this plugin's sleeps that are still out.
const sleeps: number[] = [];
// Timer id -> its queue entry, so clearTimeout can take it out.
const queued = new Map<number, Queued>();

function hasSleep(): boolean {
  return !timerState.sleepBroken && typeof (phoenix as { sleep?: unknown }).sleep === "function";
}

function hookUnload() {
  if (timerState.hooked) return;
  timerState.hooked = true;
  try {
    phoenix.onUnload(() => {
      timerState.disposed = true;
      timerState.live.clear();
      queue.length = 0;
      queued.clear();
    });
  } catch { /* no onUnload on this host (the builder's restricted host) */ }
}

function underCap(): boolean {
  const t = Date.now();
  if (t - timerState.windowStart > 1000) {
    timerState.windowStart = t;
    timerState.windowCount = 0;
  }
  if (++timerState.windowCount <= FALLBACK_CAP) return true;
  if (!timerState.droppedLogged) {
    timerState.droppedLogged = true;
    phoenix.log.warn(`[timers] more than ${FALLBACK_CAP} timers in one second without real timers; dropping the rest`);
  }
  return false;
}

function run(id: number, fn: Function, args: unknown[], once: boolean) {
  if (timerState.disposed || !timerState.live.has(id)) return;
  if (once) timerState.live.delete(id);
  try {
    fn(...args);
  } catch (e) {
    phoenix.log.error("[timers] callback threw:", e instanceof Error ? `${e.name}: ${e.message}` : String(e));
  }
}

function insert(entry: Queued) {
  let lo = 0;
  let hi = queue.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (queue[mid].due <= entry.due) lo = mid + 1;
    else hi = mid;
  }
  queue.splice(lo, 0, entry);
}

function unqueue(entry: Queued) {
  const i = queue.indexOf(entry);
  if (i >= 0) queue.splice(i, 1);
}

// A refusal is pu's RangeError ("too many waiting"); anything else (no function, a TypeError
// from a changed signature) means sleep is unusable for this plugin from now on.
function refusal(e: unknown): boolean {
  return e instanceof RangeError || /too many|already waiting|pending/i.test(String(e));
}

function logRefused(e: unknown) {
  if (timerState.refusedLogged) return;
  timerState.refusedLogged = true;
  phoenix.log.warn("[timers] phoenix.sleep is full, timers wait for a free slot:", String(e));
}

// sleep broke: what is queued runs on the fallback; intervals stop at their next tick.
function breakSleep(e: unknown) {
  timerState.sleepBroken = true;
  phoenix.log.warn("[timers] phoenix.sleep failed, timers fall back to the microtask queue:", String(e));
  for (const entry of queue.splice(0, queue.length)) {
    if (underCap()) Promise.resolve().then(entry.run);
  }
}

// Makes sure a sleep wakes by the earliest queued timer's due time.
function arm() {
  if (timerState.pumping || timerState.disposed || !queue.length || !hasSleep()) return;
  const now = Date.now();
  const due = queue[0].due;
  if (sleeps.some((wake) => wake <= due + SLACK)) return;
  const step = Math.min(Math.max(0, due - now), MAX_DELAY);
  const sleep = (phoenix as unknown as { sleep: (ms: number) => Promise<void> }).sleep;
  let p: Promise<void>;
  try {
    p = sleep(step);
  } catch (e) {
    if (refusal(e)) {
      logRefused(e);
      return;
    }
    breakSleep(e);
    return;
  }
  const wake = now + step;
  sleeps.push(wake);
  const woke = () => {
    const i = sleeps.indexOf(wake);
    if (i >= 0) sleeps.splice(i, 1);
    timerState.zeroBurst = 0;
    pump();
  };
  p.then(woke, (e) => {
    phoenix.log.warn("[timers] a sleep failed:", String(e));
    woke();
  });
}

// Runs the timers that were due and queued when it started (not ones they set, so a
// zero-delay loop still ends the turn), then arms a sleep for what is left.
function pump() {
  if (timerState.disposed) return;
  const now = Date.now() + SLACK;
  const lastSeq = timerState.seq;
  timerState.pumping = true;
  try {
    for (let i = 0; i < queue.length;) {
      const entry = queue[i];
      if (entry.due > now) break;
      if (entry.seq >= lastSeq) {
        i++;
        continue;
      }
      queue.splice(i, 1);
      entry.run();
    }
  } finally {
    timerState.pumping = false;
  }
  arm();
}

// Runs `then` after `ms`; returns its queue entry when it waits for a sleep.
function later(ms: number, then: () => void): Queued | undefined {
  if (hasSleep() && (ms > 0 || ++timerState.zeroBurst > ZERO_BURST)) {
    const entry: Queued = { due: Date.now() + Math.max(0, ms), seq: timerState.seq++, run: then };
    insert(entry);
    arm();
    return entry;
  }
  // Without sleep nothing paces a timer, zero-delay ones included: cap them all.
  if (!hasSleep() && !underCap()) return undefined;
  Promise.resolve().then(then);
  return undefined;
}

function track(id: number, entry: Queued | undefined) {
  if (entry) queued.set(id, entry);
  else queued.delete(id);
}

export function setTimeout(fn: unknown, delay?: unknown, ...args: unknown[]): number {
  if (typeof fn !== "function") return 0;
  hookUnload();
  const id = timerState.next++;
  timerState.live.add(id);
  const ms = Number(delay) || 0;
  track(id, later(ms, () => {
    queued.delete(id);
    run(id, fn, args, true);
  }));
  return id;
}

export function clearTimeout(id?: unknown) {
  if (typeof id !== "number") return;
  timerState.live.delete(id);
  const entry = queued.get(id);
  if (entry) {
    queued.delete(id);
    unqueue(entry);
  }
}

export function setInterval(fn: unknown, delay?: unknown, ...args: unknown[]): number {
  if (typeof fn !== "function") return 0;
  hookUnload();
  const id = timerState.next++;
  timerState.live.add(id);
  if (!hasSleep()) {
    // No real clock to pace it: an interval would spin the engine, so it never fires.
    phoenix.log.warn("[timers] setInterval needs phoenix.sleep; this interval will not run");
    return id;
  }
  const ms = Math.max(MIN_INTERVAL, Number(delay) || 0);
  const tick = () => {
    queued.delete(id);
    if (timerState.disposed || !timerState.live.has(id)) return;
    // sleep broke since the last tick: stop rather than run unpaced.
    if (!hasSleep()) {
      timerState.live.delete(id);
      phoenix.log.warn("[timers] phoenix.sleep stopped working; an interval was stopped");
      return;
    }
    run(id, fn, args, false);
    if (timerState.live.has(id)) track(id, later(ms, tick));
  };
  track(id, later(ms, tick));
  return id;
}

export const clearInterval = clearTimeout;

// ---------------------------------------------------------------------------
// crypto.randomUUID: Math.random based, fine for ids (TextReplace rules), NOT for secrets, which
// is why getRandomValues is deliberately left out.
export const crypto = {
  randomUUID(): string {
    const h = "0123456789abcdef";
    let s = "";
    for (let i = 0; i < 36; i++) {
      if (i === 8 || i === 13 || i === 18 || i === 23) s += "-";
      else if (i === 14) s += "4";
      else if (i === 19) s += h[(Math.random() * 4) | 8];
      else s += h[(Math.random() * 16) | 0];
    }
    return s;
  },
};

// ---------------------------------------------------------------------------
// AbortController + AbortSignal, as plugins use them: cancel their own waits and fetches.

function abortError(name: "AbortError" | "TimeoutError", message: string): Error {
  const e = new Error(message);
  e.name = name;
  return e;
}

class AbortSignalLocal extends dom.EventTarget {
  aborted = false;
  reason: unknown = undefined;
  onabort: ((event: unknown) => void) | null = null;

  /** Marks the signal aborted (once) and tells its listeners. */
  _abort(reason: unknown) {
    if (this.aborted) return;
    this.aborted = true;
    this.reason = reason === undefined ? abortError("AbortError", "This operation was aborted") : reason;
    const event = new dom.Event("abort");
    event.target = this;
    event.currentTarget = this;
    if (typeof this.onabort === "function") {
      try {
        this.onabort.call(this, event);
      } catch { /* a handler's own problem, as with listeners */ }
    }
    this.dispatchEvent(event);
  }

  throwIfAborted() {
    if (this.aborted) throw this.reason;
  }

  /** `work`, or the abort reason if the signal aborts first. */
  race<T>(work: Promise<T>): Promise<T> {
    if (this.aborted) return Promise.reject(this.reason);
    return new Promise<T>((resolve, reject) => {
      const onAbort = () => reject(this.reason);
      this.addEventListener("abort", onAbort);
      work.then(
        (value) => {
          this.removeEventListener("abort", onAbort);
          resolve(value);
        },
        (e) => {
          this.removeEventListener("abort", onAbort);
          reject(e);
        },
      );
    });
  }

  static abort(reason?: unknown): AbortSignalLocal {
    const signal = new AbortSignalLocal();
    signal._abort(reason);
    return signal;
  }

  static timeout(ms: number): AbortSignalLocal {
    const signal = new AbortSignalLocal();
    setTimeout(() => signal._abort(abortError("TimeoutError", "The operation timed out")), Math.max(0, Number(ms) || 0));
    return signal;
  }

  static any(signals: Iterable<unknown>): AbortSignalLocal {
    const out = new AbortSignalLocal();
    const list = [...signals].filter((s): s is AbortSignalLocal => s instanceof AbortSignalLocal);
    const done = list.find((s) => s.aborted);
    if (done) {
      out._abort(done.reason);
      return out;
    }
    for (const s of list) s.addEventListener("abort", () => out._abort(s.reason));
    return out;
  }
}

class AbortControllerLocal {
  readonly signal = new AbortSignalLocal();
  abort(reason?: unknown) {
    this.signal._abort(reason);
  }
}

export { AbortControllerLocal as AbortController, AbortSignalLocal as AbortSignal };

// ---------------------------------------------------------------------------
// `Function` as a module that writes to Function.prototype sees it (transpile.ts wrapBody hands
// this over only to such a module). Those writes are traps for Discord's webpack runtime:
// NoTrack's Sentry blocker hooks `Function.prototype.d`. The realm's built-ins are frozen and
// shared by every plugin, and no webpack runtime runs here, so the module gets a prototype of
// its own that inherits from the real one: its writes stay in this plugin, and reading,
// calling, `new` and `instanceof` work as with the real Function.

const RealFunction = Function;
const ownFunctionPrototype: object = Object.create(RealFunction.prototype);
export const __functionView: FunctionConstructor = new Proxy(function () {} as unknown as FunctionConstructor, {
  get(_t, key) {
    if (key === "prototype") return ownFunctionPrototype;
    if (key === Symbol.hasInstance) return (value: unknown) => value instanceof RealFunction;
    return Reflect.get(RealFunction, key);
  },
  apply: (_t, self, args) => Reflect.apply(RealFunction, self, args),
  construct: (_t, args, newTarget) => Reflect.construct(RealFunction, args, newTarget === __functionView ? RealFunction : newTarget),
});

// ---------------------------------------------------------------------------
// URL + URLSearchParams: compact, enough for http(s) URLs and query editing.

export class URLSearchParams {
  private pairs: [string, string][] = [];
  // Set by the URL these belong to: a change to them rewrites its query, as in a browser, where
  // the query text is otherwise kept exactly as it was given.
  private urlChanged?: () => void;
  constructor(init?: unknown) {
    if (init && typeof init === "object") {
      // Another URLSearchParams, a Map or pairs iterate as pairs; a plain object gives its own.
      const entries =
        Symbol.iterator in init
          ? Array.from(init as Iterable<unknown>, (pair) => Array.from(pair as Iterable<unknown>))
          : Object.entries(init as Record<string, unknown>);
      for (const [k, v] of entries as [unknown, unknown][]) this.pairs.push([String(k), String(v)]);
      return;
    }
    this.parse(init == null ? "" : String(init));
  }
  private parse(text: string) {
    this.pairs = [];
    const s = text.startsWith("?") ? text.slice(1) : text;
    for (const part of s.split("&")) {
      if (!part) continue;
      const eq = part.indexOf("=");
      const k = eq === -1 ? part : part.slice(0, eq);
      const v = eq === -1 ? "" : part.slice(eq + 1);
      this.pairs.push([decode(k), decode(v)]);
    }
  }
  /** @internal Ties these to `url`'s query (URL only). */
  static bind(params: URLSearchParams, query: string, changed: () => void) {
    params.parse(query);
    params.urlChanged = changed;
  }
  private update() {
    this.urlChanged?.();
  }
  get size() {
    return this.pairs.length;
  }
  get(k: string) {
    const p = this.pairs.find((x) => x[0] === k);
    return p ? p[1] : null;
  }
  getAll(k: string) {
    return this.pairs.filter((x) => x[0] === k).map((x) => x[1]);
  }
  has(k: string) {
    return this.pairs.some((x) => x[0] === k);
  }
  set(k: string, v: string) {
    const i = this.pairs.findIndex((x) => x[0] === k);
    if (i === -1) {
      this.pairs.push([k, String(v)]);
      this.update();
      return;
    }
    this.pairs[i][1] = String(v);
    this.pairs = this.pairs.filter((x, j) => j <= i || x[0] !== k);
    this.update();
  }
  append(k: string, v: string) {
    this.pairs.push([k, String(v)]);
    this.update();
  }
  // Like a browser's, every change rewrites the URL's query, even one that removed nothing.
  delete(k: string) {
    this.pairs = this.pairs.filter((x) => x[0] !== k);
    this.update();
  }
  sort() {
    this.pairs.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
    this.update();
  }
  forEach(fn: (v: string, k: string, self: URLSearchParams) => void) {
    for (const [k, v] of this.pairs) fn(v, k, this);
  }
  entries() {
    return this.pairs.map((p) => [p[0], p[1]] as [string, string])[Symbol.iterator]();
  }
  keys() {
    return this.pairs.map((x) => x[0])[Symbol.iterator]();
  }
  values() {
    return this.pairs.map((x) => x[1])[Symbol.iterator]();
  }
  [Symbol.iterator]() {
    return this.entries();
  }
  toString() {
    return this.pairs.map(([k, v]) => `${encode(k)}=${encode(v)}`).join("&");
  }
}

function decode(s: string): string {
  try {
    return decodeURIComponent(s.replace(/\+/g, " "));
  } catch {
    return s;
  }
}

function encode(s: string): string {
  return encodeURIComponent(s).replace(/%20/g, "+");
}

// A query as a browser keeps it from the text it was given: only what may not stand in a URL
// (spaces, quotes, angle brackets, non-ASCII) is percent-encoded; everything else, `%` codes,
// `+`, commas, bare keys, stays exactly as typed.
function queryText(raw: string): string {
  return raw.replace(/[ "'<>]|[^\x00-\x7F]+/g, (c) => {
    if (c === " ") return "%20";
    try {
      return encodeURIComponent(c);
    } catch {
      return c;
    }
  });
}

export class URL {
  protocol = "";
  username = "";
  password = "";
  hostname = "";
  port = "";
  pathname = "";
  hash = "";
  readonly searchParams = new URLSearchParams();
  // The query as given (no "?"; null for none), until searchParams change it: then their
  // serialization, or none when they are empty.
  private query: string | null = null;
  constructor(input: unknown, base?: unknown) {
    let url = String(input);
    if (base !== undefined && base !== null && !/^[a-z][a-z0-9+.-]*:/i.test(url)) {
      const b = new URL(base);
      if (url.startsWith("//")) url = `${b.protocol}${url}`;
      else if (url.startsWith("/")) url = `${b.origin}${url}`;
      else if (url.startsWith("?")) url = `${b.origin}${b.pathname}${url}`;
      else if (url.startsWith("#")) url = `${b.origin}${b.pathname}${b.search}${url}`;
      else url = `${b.origin}${b.pathname.replace(/\/[^/]*$/, "/")}${url}`;
    }
    const m = /^([a-z][a-z0-9+.-]*:)\/\/([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/i.exec(url.trim());
    if (!m) throw new TypeError(`Invalid URL: ${String(input)}`);
    this.protocol = m[1].toLowerCase();
    let host = m[2];
    const at = host.lastIndexOf("@");
    if (at > -1) {
      const user = host.slice(0, at);
      host = host.slice(at + 1);
      const c = user.indexOf(":");
      this.username = c === -1 ? user : user.slice(0, c);
      this.password = c === -1 ? "" : user.slice(c + 1);
    }
    const colon = host.lastIndexOf(":");
    if (colon > -1 && /^\d*$/.test(host.slice(colon + 1)) && !host.endsWith("]")) {
      this.hostname = host.slice(0, colon).toLowerCase();
      this.port = host.slice(colon + 1);
    } else {
      this.hostname = host.toLowerCase();
    }
    this.pathname = normalizePath(m[3] || "/");
    this.setQuery(m[4] === undefined ? null : m[4].slice(1));
    this.hash = m[5] && m[5] !== "#" ? m[5] : "";
  }
  static canParse(input: unknown, base?: unknown) {
    try {
      new URL(input, base);
      return true;
    } catch {
      return false;
    }
  }
  get host() {
    return this.port ? `${this.hostname}:${this.port}` : this.hostname;
  }
  set host(v: string) {
    const c = v.lastIndexOf(":");
    if (c > -1 && /^\d+$/.test(v.slice(c + 1))) {
      this.hostname = v.slice(0, c);
      this.port = v.slice(c + 1);
    } else {
      this.hostname = v;
      this.port = "";
    }
  }
  private setQuery(text: string | null) {
    this.query = text === null ? null : queryText(text);
    URLSearchParams.bind(this.searchParams, this.query ?? "", () => {
      this.query = this.searchParams.toString() || null;
    });
  }
  get search() {
    return this.query ? `?${this.query}` : "";
  }
  set search(v: string) {
    const text = String(v);
    this.setQuery(text === "" ? null : text.startsWith("?") ? text.slice(1) : text);
  }
  get origin() {
    return `${this.protocol}//${this.host}`;
  }
  get href() {
    const auth = this.username ? `${this.username}${this.password ? `:${this.password}` : ""}@` : "";
    const query = this.query === null ? "" : `?${this.query}`;
    return `${this.protocol}//${auth}${this.host}${this.pathname}${query}${this.hash}`;
  }
  toString() {
    return this.href;
  }
  toJSON() {
    return this.href;
  }
}

function normalizePath(p: string): string {
  if (!p.includes(".")) return p;
  const out: string[] = [];
  const parts = p.split("/");
  for (let i = 0; i < parts.length; i++) {
    const s = parts[i];
    if (s === ".") {
      if (i === parts.length - 1) out.push("");
    } else if (s === "..") {
      if (out.length > 1) out.pop();
      if (i === parts.length - 1) out.push("");
    } else out.push(s);
  }
  return out.join("/") || "/";
}

// ---------------------------------------------------------------------------
// TextEncoder / TextDecoder (UTF-8 only). QuickJS has neither.

function utf8Bytes(s: string): number[] {
  const out: number[] = [];
  for (let i = 0; i < s.length; i++) {
    let c = s.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
      const d = s.charCodeAt(i + 1);
      if (d >= 0xdc00 && d <= 0xdfff) {
        c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00);
        i++;
      }
    }
    if (c < 0x80) out.push(c);
    else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 0x3f));
    else if (c < 0x10000) out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 0x3f), 0x80 | (c & 0x3f));
    else out.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 0x3f), 0x80 | ((c >> 6) & 0x3f), 0x80 | (c & 0x3f));
  }
  return out;
}

class TextEncoderLocal {
  readonly encoding = "utf-8";
  encode(input = ""): Uint8Array {
    return new Uint8Array(utf8Bytes(String(input)));
  }
}

class TextDecoderLocal {
  readonly encoding = "utf-8";
  readonly fatal: boolean;
  readonly ignoreBOM: boolean;
  constructor(label = "utf-8", options?: { fatal?: boolean; ignoreBOM?: boolean }) {
    const l = String(label).trim().toLowerCase();
    if (l !== "utf-8" && l !== "utf8" && l !== "unicode-1-1-utf-8") throw new RangeError(`TextDecoder: only utf-8 is supported, not ${label}`);
    this.fatal = !!options?.fatal;
    this.ignoreBOM = !!options?.ignoreBOM;
  }
  decode(input?: ArrayBuffer | ArrayBufferView): string {
    if (!input) return "";
    const b = input instanceof ArrayBuffer
      ? new Uint8Array(input)
      : new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    const bad = () => {
      if (this.fatal) throw new TypeError("The encoded data was not valid utf-8");
      return 0xfffd;
    };
    let s = "";
    let i = 0;
    if (!this.ignoreBOM && b[0] === 0xef && b[1] === 0xbb && b[2] === 0xbf) i = 3;
    while (i < b.length) {
      const c = b[i++];
      let cp: number;
      let need = 0;
      let min = 0;
      if (c < 0x80) cp = c;
      else if (c >= 0xc2 && c < 0xe0) [cp, need, min] = [c & 0x1f, 1, 0x80];
      else if (c >= 0xe0 && c < 0xf0) [cp, need, min] = [c & 0x0f, 2, 0x800];
      else if (c >= 0xf0 && c < 0xf5) [cp, need, min] = [c & 0x07, 3, 0x10000];
      else {
        s += String.fromCodePoint(bad());
        continue;
      }
      let ok = true;
      for (let k = 0; k < need; k++) {
        const d = b[i];
        if (d === undefined || (d & 0xc0) !== 0x80) {
          ok = false;
          break;
        }
        cp = (cp << 6) | (d & 0x3f);
        i++;
      }
      if (!ok || cp < min || cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff)) cp = bad();
      s += String.fromCodePoint(cp);
    }
    return s;
  }
}

// ---------------------------------------------------------------------------
// Intl: QuickJS ships none, and plugins build formatters at module load (memberCount,
// reviewDB, vcNarrator...), which would throw before definePlugin. An English-only stand-in:
// numbers with grouping/fractions/percent/compact, dates as M/D/YYYY and h:mm AM/PM,
// relative times, plural rules, collation, lists. The host's real Intl wins when it has one.

type Opts = Record<string, unknown>;

function groupDigits(s: string): string {
  return s.replace(/^(-?\d+)/, (m) => m.replace(/\B(?=(\d{3})+(?!\d))/g, ","));
}

function formatNumber(value: unknown, o: Opts): string {
  if (typeof value === "bigint") return o.useGrouping === false ? value.toString() : groupDigits(value.toString());
  let v = Number(value);
  if (!Number.isFinite(v)) return Number.isNaN(v) ? "NaN" : v > 0 ? "∞" : "-∞";
  let suffix = "";
  if (o.style === "percent") {
    v *= 100;
    suffix = "%";
  }
  if (o.notation === "compact") {
    const units: [number, string][] = [[1e12, "T"], [1e9, "B"], [1e6, "M"], [1e3, "K"]];
    for (const [n, u] of units) {
      if (Math.abs(v) >= n) {
        const x = v / n;
        return (Math.abs(x) < 10 ? String(Math.round(x * 10) / 10) : String(Math.round(x))) + u + suffix;
      }
    }
  }
  const minF = typeof o.minimumFractionDigits === "number" ? o.minimumFractionDigits : 0;
  const maxF = Math.max(minF, typeof o.maximumFractionDigits === "number" ? o.maximumFractionDigits : o.style === "percent" ? 0 : 3);
  let s = v.toFixed(Math.min(20, maxF));
  if (s.includes(".")) {
    const [i, f] = s.split(".");
    let frac = f.replace(/0+$/, "");
    if (frac.length < minF) frac = frac.padEnd(minF, "0");
    s = frac ? `${i}.${frac}` : i;
  }
  if (o.useGrouping !== false) s = groupDigits(s);
  if (o.style === "currency" && typeof o.currency === "string") s = (o.currency === "USD" ? "$" : `${o.currency} `) + s;
  if (o.style === "unit" && typeof o.unit === "string") s += ` ${o.unit}`;
  return s + suffix;
}

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

type Part = { type: string; value: string };

function formatDateParts(value: unknown, o: Opts): Part[] {
  const d = value instanceof Date ? value : new Date(value === undefined ? Date.now() : Number(value));
  if (Number.isNaN(d.getTime())) return [{ type: "literal", value: "Invalid Date" }];
  const utc = o.timeZone === "UTC";
  const get = {
    y: utc ? d.getUTCFullYear() : d.getFullYear(),
    mo: utc ? d.getUTCMonth() : d.getMonth(),
    day: utc ? d.getUTCDate() : d.getDate(),
    wd: utc ? d.getUTCDay() : d.getDay(),
    h: utc ? d.getUTCHours() : d.getHours(),
    mi: utc ? d.getUTCMinutes() : d.getMinutes(),
    s: utc ? d.getUTCSeconds() : d.getSeconds(),
  };
  const anyField = ["year", "month", "day", "weekday", "hour", "minute", "second"].some((k) => k in o);
  const wantDate = "dateStyle" in o || (!anyField && !("timeStyle" in o)) || "year" in o || "month" in o || "day" in o || "weekday" in o;
  const wantTime = "timeStyle" in o || "hour" in o || "minute" in o || "second" in o;
  const out: Part[] = [];
  const push = (type: string, v: string | number) => out.push({ type, value: String(v) });
  const two = (n: number) => String(n).padStart(2, "0");
  if (wantDate) {
    if (o.dateStyle === "full" || o.weekday === "long") push("weekday", DAYS[get.wd]);
    else if (o.weekday === "short") push("weekday", DAYS[get.wd].slice(0, 3));
    if (out.length) push("literal", ", ");
    const long = o.dateStyle === "long" || o.dateStyle === "full" || o.month === "long" || o.month === "short";
    const year = o.year === "2-digit" ? two(get.y % 100) : String(get.y);
    if (long || o.dateStyle === "medium") {
      push("month", o.month === "short" || o.dateStyle === "medium" ? MONTHS[get.mo].slice(0, 3) : MONTHS[get.mo]);
      push("literal", " ");
      push("day", o.day === "2-digit" ? two(get.day) : get.day);
      push("literal", ", ");
      push("year", year);
    } else {
      push("month", o.month === "2-digit" ? two(get.mo + 1) : get.mo + 1);
      push("literal", "/");
      push("day", o.day === "2-digit" ? two(get.day) : get.day);
      push("literal", "/");
      push("year", year);
    }
  }
  if (wantTime) {
    if (out.length) push("literal", ", ");
    const h12 = o.hour12 !== false && o.hourCycle !== "h23";
    const hh = h12 ? ((get.h + 11) % 12) + 1 : get.h;
    push("hour", h12 && o.hour !== "2-digit" ? hh : two(hh));
    push("literal", ":");
    push("minute", two(get.mi));
    if ("second" in o || o.timeStyle === "medium" || o.timeStyle === "long") {
      push("literal", ":");
      push("second", two(get.s));
    }
    if (h12) {
      push("literal", " ");
      push("dayPeriod", get.h < 12 ? "AM" : "PM");
    }
  }
  return out;
}

function formatDate(value: unknown, o: Opts): string {
  return formatDateParts(value, o).map((p) => p.value).join("");
}

const nativeIntl = typeof Intl !== "undefined" ? Intl : undefined;

const resolved = (o: Opts) => (): Opts => ({ locale: "en-US", timeZone: "UTC", numberingSystem: "latn", calendar: "gregory", ...o });

// Every member is assigned in the constructor (no field initializers), so the result is the
// same whichever class-field semantics the bundler picks.
class NumberFormatLocal {
  format: (v: unknown) => string;
  resolvedOptions: () => Opts;
  constructor(_l?: unknown, o?: Opts) {
    const opts = o ?? {};
    this.format = (v) => formatNumber(v, opts);
    this.resolvedOptions = resolved(opts);
  }
  formatToParts(v: unknown) {
    return [{ type: "integer", value: this.format(v) }];
  }
}

class DateTimeFormatLocal {
  format: (d?: unknown) => string;
  formatToParts: (d?: unknown) => Part[];
  resolvedOptions: () => Opts;
  constructor(_l?: unknown, o?: Opts) {
    const opts = o ?? {};
    this.format = (d) => formatDate(d, opts);
    this.formatToParts = (d) => formatDateParts(d, opts);
    this.resolvedOptions = resolved(opts);
  }
  formatRange(a: unknown, b: unknown) {
    return `${this.format(a)} - ${this.format(b)}`;
  }
}

class RelativeTimeFormatLocal {
  format: (value: number, unit: string) => string;
  constructor(_l?: unknown, o?: Opts) {
    const opts = o ?? {};
    this.format = (value, unit) => {
      const u = String(unit).replace(/s$/, "");
      const n = Math.abs(Number(value));
      if (opts.numeric === "auto" && n === 1 && u === "day") return value < 0 ? "yesterday" : "tomorrow";
      if (opts.numeric === "auto" && n === 0) return u === "day" ? "today" : `this ${u}`;
      const label = `${formatNumber(n, {})} ${u}${n === 1 ? "" : "s"}`;
      return value < 0 || Object.is(value, -0) ? `${label} ago` : `in ${label}`;
    };
  }
}

class PluralRulesLocal {
  select: (n: number) => string;
  constructor(_l?: unknown, o?: Opts) {
    const ordinal = o?.type === "ordinal";
    this.select = (n) => {
      if (!ordinal) return n === 1 ? "one" : "other";
      const t = n % 10, h = n % 100;
      return t === 1 && h !== 11 ? "one" : t === 2 && h !== 12 ? "two" : t === 3 && h !== 13 ? "few" : "other";
    };
  }
}

class CollatorLocal {
  compare: (a: unknown, b: unknown) => number;
  constructor(_l?: unknown, o?: Opts) {
    const fold = o?.sensitivity === "base" || o?.sensitivity === "accent";
    const numeric = !!o?.numeric;
    this.compare = (a, b) => {
      let x = String(a), y = String(b);
      if (fold) {
        x = x.toLowerCase();
        y = y.toLowerCase();
      }
      if (numeric) {
        const nx = Number(x), ny = Number(y);
        if (!Number.isNaN(nx) && !Number.isNaN(ny)) return nx - ny;
      }
      return x < y ? -1 : x > y ? 1 : 0;
    };
  }
}

class ListFormatLocal {
  format: (list: Iterable<unknown>) => string;
  constructor(_l?: unknown, o?: Opts) {
    const word = o?.type === "disjunction" ? "or" : "and";
    this.format = (list) => {
      const a = [...list].map(String);
      if (a.length < 3) return a.join(` ${word} `);
      return `${a.slice(0, -1).join(", ")}, ${word} ${a[a.length - 1]}`;
    };
  }
}

class SegmenterLocal {
  segment: (s: string) => { segment: string; index: number; input: string }[];
  constructor(_l?: unknown, o?: Opts) {
    const words = o?.granularity === "word";
    this.segment = (s) => {
      const str = String(s);
      const out: { segment: string; index: number; input: string }[] = [];
      if (words) {
        for (const m of str.matchAll(/\w+|\W/g)) out.push({ segment: m[0], index: m.index ?? 0, input: str });
        return out;
      }
      let i = 0;
      for (const ch of str) {
        out.push({ segment: ch, index: i, input: str });
        i += ch.length;
      }
      return out;
    };
  }
}

class DisplayNamesLocal {
  of(code: string) {
    return code;
  }
}

// ECMA-402 lets NumberFormat, DateTimeFormat and Collator be called without `new`
// (`Intl.DateTimeFormat().resolvedOptions()` is common); the newer ones must throw then, as
// classes do.
function callable<A extends unknown[], T>(C: new (...a: A) => T, name: string) {
  const f = function (this: unknown, ...a: A): T {
    return new C(...a);
  };
  Object.defineProperty(f, "name", { value: name });
  f.prototype = C.prototype;
  (f as unknown as Opts).supportedLocalesOf = () => ["en-US"];
  return f as unknown as { new (...a: A): T; (...a: A): T; supportedLocalesOf(): string[] };
}

const IntlLocal = nativeIntl ?? {
  NumberFormat: callable(NumberFormatLocal, "NumberFormat"),
  DateTimeFormat: callable(DateTimeFormatLocal, "DateTimeFormat"),
  RelativeTimeFormat: RelativeTimeFormatLocal,
  PluralRules: PluralRulesLocal,
  Collator: callable(CollatorLocal, "Collator"),
  ListFormat: ListFormatLocal,
  Segmenter: SegmenterLocal,
  DisplayNames: DisplayNamesLocal,
  getCanonicalLocales: () => ["en-US"],
  supportedValuesOf: () => [] as string[],
};

export { IntlLocal as Intl, TextEncoderLocal as TextEncoder, TextDecoderLocal as TextDecoder };

import * as dom from "./dom";
dom.useTimers((fn, ms) => setTimeout(fn, ms), (id) => clearTimeout(id));
Object.assign(dom.window, {
  fetch,
  console,
  setTimeout,
  clearTimeout,
  setInterval,
  clearInterval,
  URL,
  URLSearchParams,
  crypto,
  Intl: IntlLocal,
  TextEncoder: TextEncoderLocal,
  TextDecoder: TextDecoderLocal,
  AbortController: AbortControllerLocal,
  AbortSignal: AbortSignalLocal,
});

export const {
  window, document, navigator, location, localStorage, sessionStorage, atob, btoa, MutationObserver, ResizeObserver,
  IntersectionObserver, Image, Audio, Event, CustomEvent, KeyboardEvent, MouseEvent, HTMLElement, Element, Node,
  EventTarget, DOMParser, getComputedStyle, matchMedia, requestAnimationFrame, cancelAnimationFrame,
  requestIdleCallback, cancelIdleCallback, WebSocket, HTMLAudioElement, HTMLMediaElement,
} = dom;

export const locals = {
  fetch,
  console,
  setTimeout,
  clearTimeout,
  setInterval,
  clearInterval,
  URL,
  URLSearchParams,
  crypto,
  Intl: IntlLocal,
  TextEncoder: TextEncoderLocal,
  TextDecoder: TextDecoderLocal,
  AbortController: AbortControllerLocal,
  AbortSignal: AbortSignalLocal,
  __functionView,
  window: dom.window,
  self: dom.window,
  document: dom.document,
  navigator: dom.navigator,
  location: dom.location,
  localStorage: dom.localStorage,
  sessionStorage: dom.sessionStorage,
  atob: dom.atob,
  btoa: dom.btoa,
  MutationObserver: dom.MutationObserver,
  ResizeObserver: dom.ResizeObserver,
  IntersectionObserver: dom.IntersectionObserver,
  Image: dom.Image,
  Audio: dom.Audio,
  Event: dom.Event,
  CustomEvent: dom.CustomEvent,
  KeyboardEvent: dom.KeyboardEvent,
  MouseEvent: dom.MouseEvent,
  HTMLElement: dom.HTMLElement,
  Element: dom.Element,
  Node: dom.Node,
  EventTarget: dom.EventTarget,
  DOMParser: dom.DOMParser,
  getComputedStyle: dom.getComputedStyle,
  matchMedia: dom.matchMedia,
  requestAnimationFrame: dom.requestAnimationFrame,
  cancelAnimationFrame: dom.cancelAnimationFrame,
  requestIdleCallback: dom.requestIdleCallback,
  cancelIdleCallback: dom.cancelIdleCallback,
  WebSocket: dom.WebSocket,
  HTMLAudioElement: dom.HTMLAudioElement,
  HTMLMediaElement: dom.HTMLMediaElement,
};

// Parameter names the built plugin's modules receive these under, in order.
export const LOCAL_NAMES = Object.keys(locals);
