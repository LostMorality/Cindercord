// SPDX-License-Identifier: GPL-3.0-or-later
// Turns what an Equicord component returns into what Phoenix can draw. resolve() renders the
// function components of an element tree (inside a HookHost, so their hooks keep state) down to
// plain elements: host tags ("div", "svg") and marker components (Menu.MenuItem, ChatBarButton,
// ...) that the shim reads by their props. Then:
//   toText      the visible text, without buttons, inputs, styles and SVG
//   firstColor  the first CSS colour on the way to that text, as 32-bit ARGB
//   toSvg       an <svg> element as SVG source, with React prop names turned into SVG ones
//   toRendered  Phoenix's Rendered ({ text, color, icons }) for accessories and decorations

import { ELEMENT, Fragment, isValidElement } from "./react";
import { HookHost } from "./hooks";

export type El = { $$typeof: symbol; type: unknown; props: Record<string, unknown>; key: unknown };

/** Marks a component the walker keeps as an element (read by its props) instead of calling it. */
export const MARKER = Symbol.for("phoenix.shim.marker");

export function marker<P = Record<string, unknown>>(name: string, render?: (props: P) => unknown): ((props: P) => unknown) & { [MARKER]: string } {
  const fn = function (props: P) {
    return render ? render(props) : (props as { children?: unknown })?.children ?? null;
  } as ((props: P) => unknown) & { [MARKER]: string; displayName?: string };
  fn[MARKER] = name;
  fn.displayName = name;
  return fn;
}

export function markerName(type: unknown): string | undefined {
  return typeof type === "function" ? (type as { [MARKER]?: string })[MARKER] : undefined;
}

export function isEl(v: unknown): v is El {
  return isValidElement(v);
}

function typeName(type: unknown): string {
  if (typeof type === "string") return type;
  if (typeof type === "function") return (type as { displayName?: string; name?: string }).displayName || (type as { name?: string }).name || "c";
  return "x";
}

const MAX_DEPTH = 60;

/**
 * Renders `node` down to host and marker elements, arrays and primitives. Function components run
 * through `host` (its hooks persist there) or once without one. A component that throws renders
 * as nothing, logged once per name.
 */
export function resolve(node: unknown, host?: HookHost | null, path = "r", depth = 0): unknown {
  if (depth > MAX_DEPTH) return null;
  if (node === null || node === undefined || typeof node === "boolean") return null;
  if (typeof node === "string" || typeof node === "number" || typeof node === "bigint") return node;
  if (Array.isArray(node)) return node.map((c, i) => resolve(c, host, `${path}.${keyOf(c, i)}`, depth + 1));
  if (typeof node === "function") return null;
  if (!isEl(node)) {
    // Iterables (Sets of children, generators) render their items; other objects render nothing.
    if (typeof node === "object" && typeof (node as Iterable<unknown>)[Symbol.iterator] === "function") {
      return resolve([...(node as Iterable<unknown>)], host, path, depth + 1);
    }
    return null;
  }
  const { type, props } = node;
  if (type === Fragment || type === undefined) return resolve(props.children, host, path, depth + 1);
  if (typeof type === "string" || markerName(type)) {
    if (!("children" in props)) return node;
    const children = resolve(props.children, host, `${path}/${typeName(type)}`, depth + 1);
    return { ...node, props: { ...props, children } };
  }
  if (typeof type === "function") {
    const childPath = `${path}/${typeName(type)}`;
    const call = () => {
      const proto = (type as { prototype?: { isReactComponent?: unknown; render?: unknown } }).prototype;
      if (proto && (proto.isReactComponent || typeof proto.render === "function")) {
        const inst = new (type as new (p: unknown) => { render(): unknown })(props);
        return inst.render();
      }
      return (type as (p: unknown) => unknown)(props);
    };
    let out: unknown;
    try {
      out = host ? host.component(childPath, call) : call();
    } catch (e) {
      warnOnce(`component ${typeName(type)} failed`, e);
      return null;
    }
    return resolve(out, host, childPath, depth + 1);
  }
  if (type && typeof type === "object") {
    // Context providers/consumers and memo/forwardRef objects: render what they wrap.
    const t = type as { $$typeof?: unknown; render?: unknown; type?: unknown };
    if (typeof t.render === "function") return resolve({ ...node, type: t.render }, host, path, depth + 1);
    if (t.type) return resolve({ ...node, type: t.type }, host, path, depth + 1);
    return resolve(props.children, host, path, depth + 1);
  }
  return null;
}

function keyOf(c: unknown, i: number): string {
  return isEl(c) && c.key !== null && c.key !== undefined ? `k${String(c.key)}` : String(i);
}

const warned = new Set<string>();
export function warnOnce(what: string, e?: unknown) {
  if (warned.has(what)) return;
  warned.add(what);
  try {
    phoenix.log.warn(`[render] ${what}${e === undefined ? "" : `: ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`}`);
  } catch { /* phoenix not ready */ }
}

/** Every element in a resolved tree, depth first. */
export function walk(tree: unknown, visit: (el: El) => boolean | void): void {
  const go = (n: unknown): boolean => {
    if (Array.isArray(n)) {
      for (const c of n) if (go(c)) return true;
      return false;
    }
    if (!isEl(n)) return false;
    if (visit(n) === true) return true;
    return go(n.props.children);
  };
  go(tree);
}

export function find(tree: unknown, pred: (el: El) => boolean): El | undefined {
  let hit: El | undefined;
  walk(tree, (el) => {
    if (pred(el)) {
      hit = el;
      return true;
    }
  });
  return hit;
}

// Tags and markers whose text is not part of what a line under a message would say.
const SILENT = new Set(["button", "svg", "style", "script", "input", "textarea", "select", "img", "video", "audio", "canvas"]);
const BLOCK = new Set(["div", "p", "li", "ul", "ol", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "section", "blockquote", "tr"]);

/** The visible text of a resolved tree. */
export function toText(tree: unknown): string {
  let out = "";
  const go = (n: unknown) => {
    if (n === null || n === undefined || typeof n === "boolean") return;
    if (typeof n === "string" || typeof n === "number" || typeof n === "bigint") {
      out += String(n);
      return;
    }
    if (Array.isArray(n)) {
      for (const c of n) go(c);
      return;
    }
    if (!isEl(n)) return;
    const t = n.type;
    if (typeof t === "string") {
      if (SILENT.has(t)) return;
      if (t === "br") {
        out += "\n";
        return;
      }
      const block = BLOCK.has(t);
      if (block && out && !out.endsWith("\n")) out += "\n";
      go(n.props.children);
      if (block && !out.endsWith("\n")) out += "\n";
      return;
    }
    const m = markerName(t);
    if (m === "Button" || m === "Clickable") return;
    go(n.props.children);
  };
  go(tree);
  return tidy(out);
}

/** Collapses whitespace, and drops separators left dangling by a removed button. */
export function tidy(s: string): string {
  return s
    .replace(/[ \t ]+/g, " ")
    .replace(/ *\n[ \n]*/g, "\n")
    .replace(/\s*[-–—]\s*\)/g, ")")
    .replace(/\(\s*\)/g, "")
    .replace(/[ ]*[-–—|:][ ]*$/g, "")
    .trim();
}

const CSS_VARS: Record<string, number> = {
  "--green-360": 0xff23a55a,
  "--green-330": 0xff2dc770,
  "--status-positive": 0xff23a55a,
  "--status-online": 0xff23a55a,
  "--text-positive": 0xff23a55a,
  "--status-danger": 0xfff23f43,
  "--red-400": 0xfff23f43,
  "--text-danger": 0xfff23f43,
  "--status-dnd": 0xfff23f43,
  "--status-warning": 0xfff0b232,
  "--status-idle": 0xfff0b232,
  "--yellow-300": 0xfff0b232,
  "--brand-500": 0xff5865f2,
  "--brand-experiment": 0xff5865f2,
  "--blurple-50": 0xff5865f2,
  "--text-link": 0xff00a8fc,
  "--interactive-active": 0xffffffff,
  "--white-500": 0xffffffff,
  "--text-muted": 0xff949ba4,
  "--text-normal": 0xffdbdee1,
  "--header-primary": 0xfff2f3f5,
};

const NAMED: Record<string, number> = {
  red: 0xffff0000,
  green: 0xff008000,
  blue: 0xff0000ff,
  white: 0xffffffff,
  black: 0xff000000,
  orange: 0xffffa500,
  yellow: 0xffffff00,
  gold: 0xffffd700,
  purple: 0xff800080,
  pink: 0xffffc0cb,
  gray: 0xff808080,
  grey: 0xff808080,
  cyan: 0xff00ffff,
  magenta: 0xffff00ff,
};

/** A CSS colour as 32-bit ARGB, or undefined for currentColor, inherit and the unknown. */
export function cssColor(v: unknown): number | undefined {
  if (typeof v === "number" && Number.isFinite(v)) return (v >>> 0) | (v <= 0xffffff ? 0xff000000 : 0);
  if (typeof v !== "string") return undefined;
  const s = v.trim().toLowerCase();
  if (!s || s === "currentcolor" || s === "inherit" || s === "none" || s === "transparent") return undefined;
  const varMatch = /^var\(\s*(--[a-z0-9-]+)\s*(?:,\s*([^)]+))?\)$/.exec(s);
  if (varMatch) return CSS_VARS[varMatch[1]] ?? (varMatch[2] ? cssColor(varMatch[2]) : undefined);
  if (s in NAMED) return NAMED[s] >>> 0;
  let m = /^#([0-9a-f]{3,8})$/.exec(s);
  if (m) {
    let h = m[1];
    if (h.length === 3 || h.length === 4) h = [...h].map((c) => c + c).join("");
    if (h.length === 6) return (0xff000000 | parseInt(h, 16)) >>> 0;
    if (h.length === 8) {
      const rgb = parseInt(h.slice(0, 6), 16);
      const a = parseInt(h.slice(6), 16);
      return ((a << 24) | rgb) >>> 0;
    }
    return undefined;
  }
  m = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+%?))?\s*\)$/.exec(s);
  if (m) {
    const c = (x: string) => Math.max(0, Math.min(255, Math.round(Number(x))));
    let a = 255;
    if (m[4] !== undefined) a = m[4].endsWith("%") ? Math.round(Number(m[4].slice(0, -1)) * 2.55) : Math.round(Number(m[4]) * 255);
    return ((Math.max(0, Math.min(255, a)) << 24) | (c(m[1]) << 16) | (c(m[2]) << 8) | c(m[3])) >>> 0;
  }
  return undefined;
}

/** The first colour set on the way down to text: style.color or a color prop. */
export function firstColor(tree: unknown): number | undefined {
  let found: number | undefined;
  walk(tree, (el) => {
    if (typeof el.type === "string" && SILENT.has(el.type)) return;
    const style = el.props.style as Record<string, unknown> | undefined;
    const c = cssColor(style?.color) ?? cssColor(el.props.color);
    if (c !== undefined) {
      found = c;
      return true;
    }
  });
  return found;
}

const ATTR_NAMES: Record<string, string> = {
  className: "class",
  htmlFor: "for",
  xlinkHref: "xlink:href",
  xmlnsXlink: "xmlns:xlink",
  xmlSpace: "xml:space",
};
// React props kept as written in SVG (camelCase is real SVG there).
const CAMEL_SVG = new Set([
  "viewBox", "preserveAspectRatio", "gradientUnits", "gradientTransform", "patternUnits", "patternTransform",
  "clipPathUnits", "maskUnits", "maskContentUnits", "stdDeviation", "baseFrequency", "numOctaves", "pathLength",
  "markerWidth", "markerHeight", "refX", "refY", "textLength", "lengthAdjust", "startOffset", "spreadMethod",
]);
const SKIP_ATTRS = new Set(["children", "key", "ref", "className", "style", "dangerouslySetInnerHTML"]);

function attrName(k: string): string {
  if (ATTR_NAMES[k]) return ATTR_NAMES[k];
  if (CAMEL_SVG.has(k) || k.startsWith("data-") || k.startsWith("aria-")) return k;
  return k.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
}

function escapeAttr(v: string): string {
  return v.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
}

/** Colours the SVG paints with other than currentColor, in order (a toggle's "on" colour). */
export interface Svg {
  svg: string;
  tint?: number;
}

/** An <svg> element (resolved) as SVG source; var(--x) colours become currentColor plus `tint`. */
export function toSvg(el: El): Svg {
  let tint: number | undefined;
  const paint = (k: string, v: string): string => {
    if (k !== "fill" && k !== "stroke" && k !== "color" && k !== "stop-color") return v;
    const low = v.trim().toLowerCase();
    if (low === "none" || low === "currentcolor" || low.startsWith("url(")) return v;
    const c = cssColor(v);
    if (low.startsWith("var(")) {
      if (tint === undefined && c !== undefined) tint = c;
      return "currentColor";
    }
    return v;
  };
  const node = (n: unknown): string => {
    if (Array.isArray(n)) return n.map(node).join("");
    if (typeof n === "string" || typeof n === "number") return escapeAttr(String(n)).replace(/>/g, "&gt;");
    if (!isEl(n) || typeof n.type !== "string") return "";
    const tag = n.type;
    let attrs = "";
    const props = n.props;
    if (tag === "svg" && props.xmlns === undefined) attrs += ` xmlns="http://www.w3.org/2000/svg"`;
    for (const k of Object.keys(props)) {
      if (SKIP_ATTRS.has(k)) continue;
      const v = props[k];
      if (v === undefined || v === null || v === false || typeof v === "function" || typeof v === "object") continue;
      const name = attrName(k);
      attrs += ` ${name}="${escapeAttr(paint(name, String(v)))}"`;
    }
    const style = props.style as Record<string, unknown> | undefined;
    if (style && typeof style === "object") {
      for (const sk of ["fill", "stroke", "color"]) {
        if (typeof style[sk] === "string" && props[sk] === undefined) attrs += ` ${sk}="${escapeAttr(paint(sk, style[sk] as string))}"`;
      }
    }
    const inner = node(props.children);
    return inner ? `<${tag}${attrs}>${inner}</${tag}>` : `<${tag}${attrs}/>`;
  };
  const svg = node(el);
  return { svg, tint };
}

/** The first <svg> in a resolved tree, as source. */
export function firstSvg(tree: unknown): Svg | undefined {
  const el = find(tree, (e) => e.type === "svg");
  return el ? toSvg(el) : undefined;
}

/** An icon component (or element) rendered once to SVG source. */
export function iconSvg(icon: unknown, props: Record<string, unknown> = { width: 24, height: 24 }): Svg | undefined {
  if (!icon) return undefined;
  try {
    const tree = resolve(isEl(icon) ? icon : { $$typeof: ELEMENT, type: icon, props, key: null });
    return firstSvg(tree);
  } catch (e) {
    warnOnce("an icon failed to render", e);
    return undefined;
  }
}

export type RenderedOut = string | { text?: string; color?: number; icons?: Array<{ svg: string; color?: number }> } | null;

/**
 * What a decoration or accessory returned, as Phoenix's Rendered. `icons` keeps the SVGs in it
 * (drawn where Phoenix draws icons), `text` everything readable.
 */
export function toRendered(tree: unknown, opts: { icons?: boolean } = {}): RenderedOut {
  if (tree === null || tree === undefined || tree === false) return null;
  const text = toText(tree);
  const color = firstColor(tree);
  const icons: Array<{ svg: string; color?: number }> = [];
  if (opts.icons) {
    walk(tree, (el) => {
      if (el.type !== "svg") return;
      const s = toSvg(el);
      if (s.svg) icons.push({ svg: s.svg, ...(s.tint !== undefined || color !== undefined ? { color: s.tint ?? color } : {}) });
      return false;
    });
  }
  if (!text && !icons.length) return null;
  const out: { text?: string; color?: number; icons?: Array<{ svg: string; color?: number }> } = {};
  if (text) out.text = text;
  if (color !== undefined) out.color = color;
  if (icons.length) out.icons = icons.slice(0, 4);
  return out;
}

/** Labels on buttons, menu rows and setting toggles (the house rule); detail goes elsewhere. */
export const LABEL_MAX = 21;

// Words a short label reads fine without ("Copy the Link" says what "Copy Link" says).
const FILLER = /\s+(?:the|a|an|your|this|that)(?=\s)/gi;
// Words a cut label must not end on ("Copy Link As").
const DANGLING = /\s+(?:and|or|as|at|by|for|from|in|into|of|on|to|with|the|a|an|your|this|that|[-–—:,;&+/])$/i;

/**
 * `text` in at most `max` characters, keeping its meaning: filler words go first, then a
 * trailing clause after punctuation, then whole words from the end. Only a label whose first
 * words alone don't fit is cut mid-word, with "…".
 */
export function fitLabel(text: string, max = LABEL_MAX): string {
  let s = text.replace(/\s+/g, " ").trim();
  if (s.length <= max) return s;
  // A long plugin name as a label: "SomeVeryLongPluginName" reads as words.
  if (!s.includes(" ") && /[a-z][A-Z]/.test(s)) s = s.replace(/(?<=[a-z])(?=[A-Z])/g, " ");
  s = s.replace(FILLER, "");
  if (s.length <= max) return s;
  const head = s.split(/\s*[,:;.!?]\s+|\s+[-–—]\s+/)[0];
  if (head.length <= max && head.includes(" ")) return head;
  // A trailing number tells sibling labels apart ("Copy Content 1", "Copy Content 2"), so the
  // words before it are cut instead.
  const numbered = /^(.*\S)\s+(#?\d+)$/.exec(s);
  if (numbered && numbered[2].length + 2 < max) {
    const words = fitLabel(numbered[1], max - numbered[2].length - 1);
    if (!words.endsWith("…")) return `${words} ${numbered[2]}`;
  }
  let out = "";
  for (const word of s.split(" ")) {
    const next = out ? `${out} ${word}` : word;
    if (next.length > max) break;
    out = next;
  }
  out = out.replace(/[\s,:;–—-]+$/, "");
  while (DANGLING.test(out)) out = out.replace(DANGLING, "").replace(/[\s,:;–—-]+$/, "");
  if (out.includes(" ") || out.length >= max / 2) return out;
  return s.slice(0, max - 1).trimEnd() + "…";
}

/** A short menu or button label: the part before " / " or " (", fitted to `max` characters. */
export function shortLabel(raw: unknown, fallback: string, max = LABEL_MAX): string {
  let s = typeof raw === "string" ? raw : isEl(raw) || Array.isArray(raw) ? toText(resolve(raw)) : "";
  s = s.split(" / ")[0].replace(/\s*\([^)]*\)\s*/g, " ").replace(/\s+/g, " ").trim();
  if (!s) s = fallback;
  return fitLabel(s, max);
}

export { HookHost };

// Message action rows one plugin already added, by label. A plugin that adds the same action
// to the message menu and the hover bar gets one row on Phoenix, where both are the same menu.
const actionLabels = new Map<string, Set<string>>();
export function claimActionLabel(owner: string, label: string): boolean {
  const key = label.trim().toLowerCase();
  let set = actionLabels.get(owner);
  if (!set) actionLabels.set(owner, (set = new Set()));
  if (set.has(key)) return false;
  set.add(key);
  return true;
}
export function resetActionLabels() {
  actionLabels.clear();
}

// Message accessories render only for messages on screen. A message action that talks to its
// plugin's accessory (Translate+ hands the result to it) renders them first, so their mount
// effects have run for that message.
const accessoryPrimers = new Set<(ctx: Phoenix.MessageContext) => void>();
export function addAccessoryPrimer(fn: (ctx: Phoenix.MessageContext) => void): () => void {
  accessoryPrimers.add(fn);
  return () => void accessoryPrimers.delete(fn);
}
export function primeAccessories(ctx: Phoenix.MessageContext) {
  for (const fn of accessoryPrimers) {
    try {
      fn(ctx);
    } catch { /* an accessory that fails to render is reported when it renders for real */ }
  }
}
