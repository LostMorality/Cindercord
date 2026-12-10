// SPDX-License-Identifier: GPL-3.0-or-later
// React as Equicord plugins see it. Phoenix has no DOM and no React: createElement builds plain
// element objects, and render.ts walks them into what Phoenix can draw (text, colours, SVG
// icons, menu rows, composer buttons). Hooks keep their state in the render.ts host that is
// rendering the component (per message accessory, per composer button, ...); called with no
// host they run once, as before, so plain non-UI code that calls them still works.

import { currentHooks } from "./hooks";

type Element = { $$typeof: symbol; type: unknown; props: Record<string, unknown>; key: unknown; ref: unknown };
export const ELEMENT = Symbol.for("phoenix.react.element");
export const Fragment = Symbol.for("phoenix.react.fragment");

export function createElement(type: unknown, props?: Record<string, unknown> | null, ...children: unknown[]): Element {
  const own: Record<string, unknown> = {};
  let key: unknown = null;
  let ref: unknown = null;
  if (props) {
    for (const k in props) {
      if (k === "key") key = props[k] ?? null;
      else if (k === "ref") ref = props[k] ?? null;
      else own[k] = props[k];
    }
  }
  // React's rule: one child is the child itself, several are an array, none leaves props.children.
  if (children.length === 1) own.children = children[0];
  else if (children.length > 1) own.children = children;
  const defaults = type && (typeof type === "function" || typeof type === "object")
    ? (type as { defaultProps?: Record<string, unknown> }).defaultProps
    : undefined;
  if (defaults && typeof defaults === "object") {
    for (const k in defaults) if (own[k] === undefined) own[k] = defaults[k];
  }
  return { $$typeof: ELEMENT, type, props: own, key, ref };
}

export function isValidElement(v: unknown): v is Element {
  return !!v && typeof v === "object" && (v as Element).$$typeof === ELEMENT;
}

export function cloneElement(el: Element, props?: Record<string, unknown> | null, ...children: unknown[]): Element {
  if (!isValidElement(el)) return el;
  const merged: Record<string, unknown> = { ...el.props, ...(props ?? {}) };
  if (props && "key" in props) delete merged.key;
  const out = createElement(el.type, merged, ...children);
  if (!children.length) out.props.children = el.props.children;
  out.key = props && "key" in props ? props.key : el.key;
  return out;
}

// Hooks. With a host (render.ts) they keep state per component; without one they run once.
export function useState<T>(init: T | (() => T)): [T, (v: T | ((prev: T) => T)) => void] {
  const h = currentHooks();
  if (h) return h.useState(init);
  const value = typeof init === "function" ? (init as () => T)() : init;
  return [value, () => {}];
}
export function useReducer<S, A>(reducer: (s: S, a: A) => S, init: S, initFn?: (i: S) => S): [S, (a: A) => void] {
  const h = currentHooks();
  if (h) return h.useReducer(reducer, init, initFn);
  return [initFn ? initFn(init) : init, () => {}];
}
export function useEffect(fn: () => void | (() => void), deps?: unknown[]) {
  const h = currentHooks();
  if (h) return h.useEffect(fn, deps);
  try {
    fn();
  } catch { /* a one-shot effect outside any host */ }
}
export function useLayoutEffect(fn: () => void | (() => void), deps?: unknown[]) {
  useEffect(fn, deps);
}
export const useInsertionEffect = useLayoutEffect;
export function useRef<T>(init: T): { current: T } {
  const h = currentHooks();
  return h ? h.useRef(init) : { current: init };
}
export function useMemo<T>(factory: () => T, deps?: unknown[]): T {
  const h = currentHooks();
  return h ? h.useMemo(factory, deps) : factory();
}
export function useCallback<T>(cb: T, deps?: unknown[]): T {
  const h = currentHooks();
  return h ? h.useMemo(() => cb, deps) : cb;
}
export function useContext(ctx?: { _currentValue?: unknown }) {
  return ctx && typeof ctx === "object" ? ctx._currentValue : undefined;
}
export function useSyncExternalStore<T>(_subscribe: unknown, getSnapshot: () => T): T {
  return getSnapshot();
}
export function useId(): string {
  const h = currentHooks();
  return h ? h.useId() : ":r0:";
}
export function useDeferredValue<T>(v: T): T {
  return v;
}
export function useTransition(): [boolean, (fn: () => void) => void] {
  return [false, (fn) => fn()];
}
export function useImperativeHandle() {}
export function useDebugValue() {}
export function memo<T>(c: T): T {
  return c;
}
export function forwardRef<T>(render: T): T {
  return render;
}
export function lazy<T>(_load: () => Promise<{ default: T }>): () => null {
  return () => null;
}
export function createContext<T>(d: T) {
  const ctx: { _currentValue: T; Provider?: unknown; Consumer?: unknown; displayName?: string } = { _currentValue: d };
  ctx.Provider = function Provider(props: { children?: unknown }) {
    return props?.children ?? null;
  };
  ctx.Consumer = function Consumer(props: { children?: unknown }) {
    return typeof props?.children === "function" ? (props.children as (v: T) => unknown)(ctx._currentValue) : null;
  };
  return ctx;
}
export function createRef<T>(): { current: T | null } {
  return { current: null };
}
export function startTransition(fn: () => void) {
  fn();
}
export class Component<P = Record<string, unknown>, S = Record<string, unknown>> {
  props: P;
  state: S = {} as S;
  constructor(props: P) {
    this.props = props;
  }
  setState(update: Partial<S> | ((s: S) => Partial<S>)) {
    const next = typeof update === "function" ? update(this.state) : update;
    this.state = { ...this.state, ...next };
  }
  forceUpdate() {}
  render(): unknown {
    return null;
  }
}
(Component.prototype as unknown as { isReactComponent: object }).isReactComponent = {};
export class PureComponent<P = Record<string, unknown>, S = Record<string, unknown>> extends Component<P, S> {}

export const Children = {
  toArray(children: unknown): unknown[] {
    const out: unknown[] = [];
    const walk = (c: unknown) => {
      if (Array.isArray(c)) c.forEach(walk);
      else if (c !== null && c !== undefined && typeof c !== "boolean") out.push(c);
    };
    walk(children);
    return out;
  },
  map<T>(children: unknown, fn: (c: unknown, i: number) => T): T[] {
    return Children.toArray(children).map(fn);
  },
  forEach(children: unknown, fn: (c: unknown, i: number) => void) {
    Children.toArray(children).forEach(fn);
  },
  count(children: unknown): number {
    return Children.toArray(children).length;
  },
  only(children: unknown): unknown {
    return Children.toArray(children)[0];
  },
};

export const React = {
  createElement,
  cloneElement,
  isValidElement,
  Fragment,
  StrictMode: Fragment,
  Suspense: Fragment,
  useState,
  useEffect,
  useLayoutEffect,
  useInsertionEffect,
  useRef,
  useMemo,
  useCallback,
  useReducer,
  useContext,
  useSyncExternalStore,
  useId,
  useDeferredValue,
  useTransition,
  useImperativeHandle,
  useDebugValue,
  memo,
  forwardRef,
  lazy,
  createContext,
  createRef,
  startTransition,
  Component,
  PureComponent,
  Children,
  version: "19.0.0",
};
export default React;
