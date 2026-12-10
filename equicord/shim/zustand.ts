// SPDX-License-Identifier: GPL-3.0-or-later
// Discord's bundled zustand, as Equicord's @webpack/common exports it (zustandCreate,
// zustandPersist). Plugins build their stores with it (Streaks, Decor, SongSpotlight), usually
// as proxyLazy(() => zustandCreate(...)), and call getState()/setState() from flux handlers.
// The returned store is a function too (React's useStore hook): called with a selector it
// answers that selector over the current state, since nothing here re-renders.

type State = Record<string, unknown>;
type Listener = (state: State, previous: State) => void;
type SetState = (partial: unknown, replace?: boolean) => void;
type GetState = () => State;
export interface StoreApi {
  getState: GetState;
  getInitialState: GetState;
  setState: SetState;
  subscribe: (listener: Listener) => () => void;
  destroy: () => void;
  persist?: PersistApi;
}
type Initializer = (set: SetState, get: GetState, api: StoreApi) => State;

function createStoreApi(init: Initializer): StoreApi {
  let state: State = {};
  const listeners = new Set<Listener>();
  const setState: SetState = (partial, replace) => {
    const next = typeof partial === "function" ? (partial as (s: State) => unknown)(state) : partial;
    if (next === state || next === undefined || next === null) return;
    const previous = state;
    state = replace || typeof next !== "object" ? (next as State) : Object.assign({}, state, next);
    for (const l of [...listeners]) {
      try {
        l(state, previous);
      } catch (e) {
        phoenix.log.warn("[zustand] a subscriber failed:", String(e));
      }
    }
  };
  const getState: GetState = () => state;
  const api: StoreApi = {
    getState,
    getInitialState: () => initial,
    setState,
    subscribe(listener) {
      if (typeof listener !== "function") return () => {};
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    destroy: () => listeners.clear(),
  };
  const initial = (state = init(setState, getState, api) ?? {});
  return api;
}

/** zustand's create, curried or not: create(init) and create()(init). */
export function zustandCreate(init?: Initializer): unknown {
  if (init === undefined) return (later: Initializer) => zustandCreate(later);
  const api = createStoreApi(init);
  const useStore = (selector?: (s: State) => unknown) => (typeof selector === "function" ? selector(api.getState()) : api.getState());
  return Object.assign(useStore, api);
}

interface PersistStorageLike {
  getItem(name: string): unknown;
  setItem(name: string, value: unknown): unknown;
  removeItem?(name: string): unknown;
}
interface PersistOptions {
  name?: string;
  storage?: PersistStorageLike;
  getStorage?: () => PersistStorageLike;
  partialize?: (s: State) => unknown;
  version?: number;
  merge?: (persisted: unknown, current: State) => State;
  migrate?: (persisted: unknown, version: number) => unknown;
  onRehydrateStorage?: (s: State) => ((s: State | undefined, error?: unknown) => void) | void;
  skipHydration?: boolean;
}
interface PersistApi {
  rehydrate: () => Promise<void>;
  hasHydrated: () => boolean;
  clearStorage: () => void;
  getOptions: () => PersistOptions;
  setOptions: (o: PersistOptions) => void;
  onHydrate: (fn: (s: State) => void) => () => void;
  onFinishHydration: (fn: (s: State) => void) => () => void;
}

const isThenable = (v: unknown): v is PromiseLike<unknown> =>
  !!v && (typeof v === "object" || typeof v === "function") && typeof (v as { then?: unknown }).then === "function";

// Saved under the plugin's own phoenix.storage when the plugin gives no storage of its own.
const STORAGE_PREFIX = "\u0000zustand:";
const phoenixStorage: PersistStorageLike = {
  getItem: (name) => phoenix.storage.get(STORAGE_PREFIX + name) ?? null,
  // Functions in the state (its actions) are not data: JSON drops them.
  setItem: (name, value) => phoenix.storage.set(STORAGE_PREFIX + name, JSON.parse(JSON.stringify(value ?? null))),
  removeItem: (name) => phoenix.storage.delete(STORAGE_PREFIX + name),
};

/**
 * zustand's persist middleware: the state's `partialize` share is saved as { state, version }
 * after every change and read back once at creation (later when the storage is async), then
 * onRehydrateStorage's callback runs, as zustand does.
 */
export function zustandPersist(init: Initializer, options: PersistOptions = {}): Initializer {
  return (set, get, api) => {
    let opts: PersistOptions = { version: 0, ...options };
    const storage = (): PersistStorageLike => opts.storage ?? opts.getStorage?.() ?? phoenixStorage;
    const name = () => opts.name || "store";
    let hydrated = false;
    const onHydrate = new Set<(s: State) => void>();
    const onFinish = new Set<(s: State) => void>();
    // While create() is still running the store holds no state yet, so the first (synchronous)
    // hydration reads and writes this one, which becomes the store's state when create() returns.
    let creating: State | undefined;
    const current: GetState = () => creating ?? get();
    const setNow: SetState = (partial, replace) => {
      if (!creating) return set(partial, replace);
      const next = typeof partial === "function" ? (partial as (s: State) => unknown)(creating) : partial;
      if (next === creating || next === undefined || next === null) return;
      creating = replace || typeof next !== "object" ? (next as State) : Object.assign({}, creating, next);
    };

    const save = () => {
      try {
        const picked = opts.partialize ? opts.partialize(current()) : { ...current() };
        const r = storage().setItem(name(), { state: picked, version: opts.version ?? 0 });
        if (isThenable(r)) r.then(undefined, (e) => phoenix.log.warn(`[zustand] ${name()}: could not save:`, String(e)));
      } catch (e) {
        phoenix.log.warn(`[zustand] ${name()}: could not save:`, String(e));
      }
    };
    const setAndSave: SetState = (partial, replace) => {
      setNow(partial, replace);
      save();
    };
    api.setState = setAndSave;

    const apply = (raw: unknown) => {
      let value = raw;
      if (typeof value === "string") {
        try {
          value = JSON.parse(value);
        } catch {
          value = null;
        }
      }
      if (!value || typeof value !== "object") return;
      let saved = "state" in (value as State) ? (value as State).state : value;
      const version = typeof (value as State).version === "number" ? ((value as State).version as number) : 0;
      if (version !== (opts.version ?? 0) && typeof opts.migrate === "function") saved = opts.migrate(saved, version);
      const merged = opts.merge ? opts.merge(saved, current()) : Object.assign({}, current(), saved as State);
      setNow(merged, true);
    };

    const rehydrate = (): Promise<void> => {
      for (const fn of onHydrate) fn(current());
      const after = opts.onRehydrateStorage?.(current()) ?? undefined;
      const finish = (error?: unknown) => {
        hydrated = true;
        try {
          const r = after?.(current(), error);
          if (isThenable(r)) r.then(undefined, (e) => phoenix.log.warn(`[zustand] ${name()}: after loading:`, String(e)));
        } catch (e) {
          phoenix.log.warn(`[zustand] ${name()}: after loading:`, String(e));
        }
        for (const fn of onFinish) fn(current());
      };
      let read: unknown;
      try {
        read = storage().getItem(name());
      } catch (e) {
        finish(e);
        return Promise.resolve();
      }
      if (isThenable(read)) {
        return Promise.resolve(read).then(
          (v) => {
            apply(v);
            finish();
          },
          (e) => finish(e),
        );
      }
      apply(read);
      finish();
      return Promise.resolve();
    };

    api.persist = {
      rehydrate,
      hasHydrated: () => hydrated,
      clearStorage: () => void storage().removeItem?.(name()),
      getOptions: () => opts,
      setOptions: (o) => void (opts = { ...opts, ...o }),
      onHydrate: (fn) => (onHydrate.add(fn), () => void onHydrate.delete(fn)),
      onFinishHydration: (fn) => (onFinish.add(fn), () => void onFinish.delete(fn)),
    };

    const initial = init(setAndSave, current, api);
    api.getInitialState = () => initial;
    if (opts.skipHydration) return initial;
    // Read now, as zustand does: a sync storage is applied before create() returns, and an async
    // one has its read queued ahead of any save a set() right after creation makes.
    creating = initial ?? {};
    try {
      void rehydrate().then(undefined, (e) => phoenix.log.warn(`[zustand] ${name()}: could not load:`, String(e)));
    } catch (e) {
      phoenix.log.warn(`[zustand] ${name()}: could not load:`, String(e));
    }
    const hydratedState = creating;
    creating = undefined;
    return hydratedState;
  };
}
