// SPDX-License-Identifier: GPL-3.0-or-later
// @api/DataStore -> phoenix.storage (per-plugin JSON KV, persisted on change).
// Equicord's DataStore is idb-keyval: async, values kept by structured clone, and separate
// stores from createStore(db, store). phoenix.storage is sync and keeps JSON, so values are
// stored in a tagged encoding that brings Map, Set, Date, BigInt, RegExp, binary data, undefined
// and non-finite numbers back as they were saved, and every get hands out a fresh copy (as
// IndexedDB does). Keys of a createStore() store carry its name, so keys(store) / clear(store)
// only see their own. Values saved by older shims (plain JSON) read back unchanged.

export type IDBValidKey = string | number;

export interface UseStore {
  readonly __store: string;
}

const WRAP = "\u0000ds"; // marks a value in this encoding
const TAG = "\u0000t"; // marks an encoded non-JSON value inside one

function storeOf(store?: UseStore): string {
  return store && typeof store.__store === "string" ? store.__store : "";
}

function fullKey(key: IDBValidKey, store?: UseStore): string {
  const name = storeOf(store);
  return name ? `\u0000${name}\u0000${String(key)}` : String(key);
}

function ownKey(raw: string, store?: UseStore): string | undefined {
  const name = storeOf(store);
  if (!name) return raw.startsWith("\u0000") ? undefined : raw;
  const prefix = `\u0000${name}\u0000`;
  return raw.startsWith(prefix) ? raw.slice(prefix.length) : undefined;
}

function cloneError(what: string): Error {
  const e = new Error(`${what} could not be cloned.`);
  e.name = "DataCloneError";
  return e;
}

function bytesOf(view: ArrayBuffer | ArrayBufferView): number[] {
  const u8 = view instanceof ArrayBuffer
    ? new Uint8Array(view)
    : new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
  return Array.from(u8);
}

const VIEWS: Record<string, unknown> = {
  Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array,
  Float32Array, Float64Array,
  ...(typeof BigInt64Array === "function" ? { BigInt64Array, BigUint64Array } : {}),
};

async function encode(value: unknown, seen: Set<object>): Promise<unknown> {
  switch (typeof value) {
    case "string":
    case "boolean":
      return value;
    case "number":
      return Number.isFinite(value) && !Object.is(value, -0) ? value : { [TAG]: "num", v: Object.is(value, -0) ? "-0" : String(value) };
    case "bigint":
      return { [TAG]: "bigint", v: value.toString() };
    case "undefined":
      return { [TAG]: "undef" };
    case "function":
    case "symbol":
      throw cloneError(typeof value);
  }
  if (value === null) return null;
  const obj = value as object;
  if (seen.has(obj)) throw cloneError("A value with a cycle");
  seen.add(obj);
  try {
    if (Array.isArray(obj)) {
      const out: unknown[] = [];
      for (let i = 0; i < obj.length; i++) out.push(await encode(obj[i], seen));
      return out;
    }
    if (obj instanceof Date) return { [TAG]: "date", v: obj.getTime() };
    if (obj instanceof RegExp) return { [TAG]: "regexp", v: obj.source, f: obj.flags };
    if (obj instanceof Map) {
      const out: unknown[] = [];
      for (const [k, v] of obj) out.push([await encode(k, seen), await encode(v, seen)]);
      return { [TAG]: "map", v: out };
    }
    if (obj instanceof Set) {
      const out: unknown[] = [];
      for (const v of obj) out.push(await encode(v, seen));
      return { [TAG]: "set", v: out };
    }
    if (obj instanceof ArrayBuffer) return { [TAG]: "buf", v: bytesOf(obj) };
    if (ArrayBuffer.isView(obj)) {
      const kind = obj.constructor?.name ?? "Uint8Array";
      return { [TAG]: "view", k: kind in VIEWS || kind === "DataView" ? kind : "Uint8Array", v: bytesOf(obj) };
    }
    if (typeof Blob === "function" && obj instanceof Blob) {
      return { [TAG]: "blob", type: obj.type, v: bytesOf(await obj.arrayBuffer()) };
    }
    if (obj instanceof Error) return { [TAG]: "error", name: obj.name, v: obj.message };
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(obj)) out[k] = await encode(v, seen);
    // A plain object that happens to use the tag key: keep it apart from encoded values.
    return TAG in out ? { [TAG]: "obj", v: Object.entries(out) } : out;
  } finally {
    seen.delete(obj);
  }
}

function decode(value: unknown): unknown {
  if (value === null || typeof value !== "object") return value;
  if (Array.isArray(value)) return value.map(decode);
  const obj = value as Record<string, unknown>;
  const tag = obj[TAG];
  if (typeof tag !== "string") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(obj)) out[k] = decode(v);
    return out;
  }
  const v = obj.v;
  switch (tag) {
    case "num":
      return Number(v);
    case "bigint":
      return BigInt(String(v));
    case "undef":
      return undefined;
    case "date":
      return new Date(Number(v));
    case "regexp":
      return new RegExp(String(v), String(obj.f ?? ""));
    case "map":
      return new Map((v as [unknown, unknown][]).map(([k, x]) => [decode(k), decode(x)]));
    case "set":
      return new Set((v as unknown[]).map(decode));
    case "buf":
      return new Uint8Array(v as number[]).buffer;
    case "view": {
      const buf = new Uint8Array(v as number[]).buffer;
      const kind = String(obj.k);
      if (kind === "DataView") return new DataView(buf);
      const View = (VIEWS[kind] ?? Uint8Array) as new (b: ArrayBuffer) => ArrayBufferView;
      return new View(buf);
    }
    case "blob": {
      const bytes = new Uint8Array(v as number[]);
      return typeof Blob === "function" ? new Blob([bytes], { type: String(obj.type ?? "") }) : bytes.buffer;
    }
    case "error": {
      const e = new Error(String(v));
      e.name = String(obj.name ?? "Error");
      return e;
    }
    case "obj": {
      const out: Record<string, unknown> = {};
      for (const [k, x] of v as [string, unknown][]) out[k] = decode(x);
      return out;
    }
    default:
      return obj;
  }
}

function read<T>(raw: string): T | undefined {
  const stored = phoenix.storage.get<unknown>(raw);
  if (stored && typeof stored === "object" && !Array.isArray(stored) && (stored as Record<string, unknown>)[WRAP] === 1) {
    return decode((stored as Record<string, unknown>).v) as T;
  }
  // Saved by an older shim as plain JSON: a fresh copy, so callers can't change the live store.
  return stored === undefined ? undefined : decode(stored) as T;
}

async function write(raw: string, value: unknown): Promise<void> {
  const encoded = await encode(value, new Set());
  phoenix.storage.set(raw, { [WRAP]: 1, v: encoded });
}

function rawKeys(store?: UseStore): [string, string][] {
  const out: [string, string][] = [];
  for (const raw of phoenix.storage.keys()) {
    const key = ownKey(raw, store);
    if (key !== undefined) out.push([raw, key]);
  }
  return out;
}

// idb-keyval runs each call as its own IndexedDB transaction, in the order the calls were made.
// Encoding a value can wait (once per nested value, and on Blobs), so every call goes through
// one queue: a later set can't land before an earlier one, a get sees the sets made before it,
// and update() reads the value the earlier calls left.
let queue: Promise<unknown> = Promise.resolve();
function inOrder<T>(op: () => T | Promise<T>): Promise<T> {
  const run = queue.then(op);
  queue = run.catch(() => {});
  return run;
}

export function get<T = unknown>(key: IDBValidKey, store?: UseStore): Promise<T | undefined> {
  return inOrder(() => read<T>(fullKey(key, store)));
}
export function set(key: IDBValidKey, value: unknown, store?: UseStore): Promise<void> {
  return inOrder(() => write(fullKey(key, store), value));
}
export function setMany(entries: [IDBValidKey, unknown][], store?: UseStore): Promise<void> {
  return inOrder(async () => {
    for (const [key, value] of entries) await write(fullKey(key, store), value);
  });
}
export function getMany<T = unknown>(keys: IDBValidKey[], store?: UseStore): Promise<(T | undefined)[]> {
  return inOrder(() => keys.map((key) => read<T>(fullKey(key, store))));
}
export function update<T = unknown>(
  key: IDBValidKey,
  updater: (old: T | undefined) => T,
  store?: UseStore,
): Promise<void> {
  return inOrder(() => {
    const raw = fullKey(key, store);
    return write(raw, updater(read<T>(raw)));
  });
}
export function del(key: IDBValidKey, store?: UseStore): Promise<void> {
  return inOrder(() => {
    phoenix.storage.delete(fullKey(key, store));
  });
}
export function delMany(keys: IDBValidKey[], store?: UseStore): Promise<void> {
  return inOrder(() => {
    for (const key of keys) phoenix.storage.delete(fullKey(key, store));
  });
}
export function clear(store?: UseStore): Promise<void> {
  return inOrder(() => {
    for (const [raw] of rawKeys(store)) phoenix.storage.delete(raw);
  });
}
export function keys(store?: UseStore): Promise<string[]> {
  return inOrder(() => rawKeys(store).map(([, key]) => key));
}
export function values<T = unknown>(store?: UseStore): Promise<(T | undefined)[]> {
  return inOrder(() => rawKeys(store).map(([raw]) => read<T>(raw)));
}
export function entries<T = unknown>(store?: UseStore): Promise<[string, T | undefined][]> {
  return inOrder(() => rawKeys(store).map(([raw, key]) => [key, read<T>(raw)] as [string, T | undefined]));
}
export function createStore(dbName: string, storeName: string): UseStore {
  // idb-keyval's default store; plugins that name it share the plain keys.
  const name = dbName === "keyval-store" && storeName === "keyval" ? "" : `${dbName}/${storeName}`;
  return { __store: name };
}
export function promisifyRequest<T = unknown>(request: { result?: T; error?: unknown } | Promise<T>): Promise<T> {
  if (request instanceof Promise) return request;
  return request.error ? Promise.reject(request.error) : Promise.resolve(request.result as T);
}

export const DataStore = {
  get, set, setMany, getMany, update, del, delMany, clear, keys, values, entries, createStore, promisifyRequest,
};
export default DataStore;
