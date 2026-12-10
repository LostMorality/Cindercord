// SPDX-License-Identifier: GPL-3.0-or-later
// The hook state behind react.ts. A HookHost belongs to one thing Phoenix draws (a message's
// accessory, a composer button, a member's decoration) and keeps every component's hooks
// across renders, by the component's place in the tree. setState (and a changed dependency)
// asks the host's owner to draw again, through `onChange`; effects run after each render and
// their cleanups run when the component leaves the tree or the host is disposed.

type Deps = readonly unknown[] | undefined;

interface Slot {
  value?: unknown;
  deps?: Deps;
  cleanup?: (() => void) | void;
  set?: (v: unknown) => void;
}

export interface Hooks {
  useState<T>(init: T | (() => T)): [T, (v: T | ((prev: T) => T)) => void];
  useReducer<S, A>(reducer: (s: S, a: A) => S, init: S, initFn?: (i: S) => S): [S, (a: A) => void];
  useEffect(fn: () => void | (() => void), deps?: Deps): void;
  useRef<T>(init: T): { current: T };
  useMemo<T>(factory: () => T, deps?: Deps): T;
  useId(): string;
}

let current: Hooks | null = null;

/** The hooks of the component being rendered now, or null outside any host. */
export function currentHooks(): Hooks | null {
  return current;
}

function depsChanged(a: Deps, b: Deps): boolean {
  if (!a || !b) return true;
  if (a.length !== b.length) return true;
  for (let i = 0; i < a.length; i++) if (!Object.is(a[i], b[i])) return true;
  return false;
}

function report(what: string, e: unknown) {
  try {
    phoenix.log.error(`[react] ${what}:`, e instanceof Error ? `${e.name}: ${e.message}` : String(e));
  } catch { /* phoenix not ready */ }
}

export class HookHost {
  private slots = new Map<string, Slot[]>();
  private seen = new Set<string>();
  private effects: Array<() => void> = [];
  private rendering = false;
  private dirty = false;
  private queued = false;
  private disposed = false;

  constructor(private readonly onChange: () => void) {}

  /** Runs `fn` as the component at `path`: its hooks read and write this host's slots. */
  component<T>(path: string, fn: () => T): T {
    this.seen.add(path);
    let slots = this.slots.get(path);
    if (!slots) this.slots.set(path, (slots = []));
    let index = 0;
    const host = this;
    const slot = (): Slot => {
      const s = slots![index] ?? (slots![index] = {});
      index++;
      return s;
    };
    const hooks: Hooks = {
      useState<T>(init: T | (() => T)) {
        const s = slot();
        if (!("value" in s)) s.value = typeof init === "function" ? (init as () => T)() : init;
        if (!s.set) {
          s.set = (v: unknown) => {
            const next = typeof v === "function" ? (v as (p: unknown) => unknown)(s.value) : v;
            if (Object.is(next, s.value)) return;
            s.value = next;
            host.changed();
          };
        }
        return [s.value as T, s.set as (v: T | ((prev: T) => T)) => void];
      },
      useReducer<S, A>(reducer: (s: S, a: A) => S, init: S, initFn?: (i: S) => S) {
        const s = slot();
        if (!("value" in s)) s.value = initFn ? initFn(init) : init;
        if (!s.set) {
          s.set = (a: unknown) => {
            const next = reducer(s.value as S, a as A);
            if (Object.is(next, s.value)) return;
            s.value = next;
            host.changed();
          };
        }
        return [s.value as S, s.set as (a: A) => void];
      },
      useEffect(fn: () => void | (() => void), deps?: Deps) {
        const s = slot();
        if (!depsChanged(s.deps, deps) && "deps" in s) return;
        s.deps = deps ? [...deps] : undefined;
        host.effects.push(() => {
          if (typeof s.cleanup === "function") {
            try {
              s.cleanup();
            } catch (e) {
              report("effect cleanup failed", e);
            }
          }
          s.cleanup = undefined;
          try {
            s.cleanup = fn();
          } catch (e) {
            report("effect failed", e);
          }
        });
      },
      useRef<T>(init: T) {
        const s = slot();
        if (!("value" in s)) s.value = { current: init };
        return s.value as { current: T };
      },
      useMemo<T>(factory: () => T, deps?: Deps) {
        const s = slot();
        if (!("value" in s) || depsChanged(s.deps, deps)) {
          s.value = factory();
          s.deps = deps ? [...deps] : undefined;
        }
        return s.value as T;
      },
      useId() {
        slot();
        return `:${path.replace(/[^A-Za-z0-9]/g, "")}${index}:`;
      },
    };
    const saved = current;
    current = hooks;
    try {
      return fn();
    } finally {
      current = saved;
    }
  }

  /**
   * One render pass: `fn` renders the tree (calling component() for each component), then the
   * effects it queued run, then components that left the tree are cleaned up. A setState during
   * the pass renders again right after it, a few times at most.
   */
  render<T>(fn: () => T): T {
    if (this.disposed) return fn();
    let out!: T;
    for (let pass = 0; pass < 4; pass++) {
      this.rendering = true;
      this.dirty = false;
      this.seen = new Set();
      try {
        out = fn();
      } finally {
        this.rendering = false;
      }
      for (const [path, slots] of [...this.slots]) {
        if (this.seen.has(path)) continue;
        this.slots.delete(path);
        for (const s of slots) this.cleanupSlot(s);
      }
      const effects = this.effects.splice(0);
      for (const e of effects) e();
      if (!this.dirty) break;
    }
    return out;
  }

  private cleanupSlot(s: Slot) {
    if (typeof s.cleanup === "function") {
      try {
        s.cleanup();
      } catch (e) {
        report("effect cleanup failed", e);
      }
    }
    s.cleanup = undefined;
  }

  private changed() {
    if (this.disposed) return;
    if (this.rendering) {
      this.dirty = true;
      return;
    }
    if (this.queued) return;
    this.queued = true;
    void Promise.resolve().then(() => {
      this.queued = false;
      if (this.disposed) return;
      try {
        this.onChange();
      } catch (e) {
        report("redraw failed", e);
      }
    });
  }

  /** Asks the owner to draw again, as a setState would. */
  invalidate() {
    this.changed();
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    for (const slots of this.slots.values()) for (const s of slots) this.cleanupSlot(s);
    this.slots.clear();
  }
}
