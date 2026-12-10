// SPDX-License-Identifier: GPL-3.0-or-later
// Equicord's definePluginSettings -> phoenix.settings.define.
// Equicord: settings.store.<key> reads the live value; options use `description`.
// Phoenix: settings.define({key:{type,title,description,default,options}}) returns an object
// whose properties read the live value. We adapt names and option types.
// CUSTOM settings have no control on the page, but plugins keep their saved state in them
// (CustomCommands' tags, TextReplace's rules), so they are kept as JSON in phoenix.storage.

import { LABEL_MAX, fitLabel } from "./render";
import { OptionType } from "./runtime";

interface EquiSettingDef {
  type: OptionType;
  description?: string;
  default?: unknown;
  options?: Array<{ label: string; value: string | number | boolean; default?: boolean }>;
  restartNeeded?: boolean;
  onChange?: (value: unknown) => void;
  // ignored Equicord fields (markers, componentProps, ...) are allowed
  [k: string]: unknown;
}

// The phoenix.storage key CUSTOM settings are kept under. DataStore's keys never start with
// two NULs (its default store skips keys that start with one, a named store's start with one
// plus the store's name), so no DataStore call can see or clear it.
const CUSTOM_KEY = "\u0000\u0000settings";

// Equicord's default for a key: its `default`, or for a SELECT the option marked default.
function defaultOf(s: EquiSettingDef | undefined): unknown {
  if (!s) return undefined;
  if (s.default !== undefined || s.type !== OptionType.SELECT) return s.default;
  return s.options?.find((o) => o.default)?.value;
}

// On the phone, settings for parts of Discord's desktop screen (chat bar buttons, context
// menus, message hover buttons) were kept but never shown. Desktop Cindercord has those
// surfaces, so every setting is shown here; the hook stays so the phone rule has one place.
function onlyForDesktopUi(_s: EquiSettingDef | undefined): boolean {
  return false;
}

// The toggle's name, as Equicord's settings page shows it: the setting's displayName, or its key
// in words ("ignoreMuted" is "Ignore Muted").
function fullName(key: string, s: EquiSettingDef): string {
  if (typeof s.displayName === "string" && s.displayName.trim()) return s.displayName.trim();
  const words = key.split(/(?=[A-Z][a-z])|(?<=[a-z])(?=[A-Z])|[_\s-]+/).filter(Boolean);
  return words.map((w) => w[0].toUpperCase() + w.slice(1)).join(" ") || key;
}

// Shorter names for `words` that keep its own words (those after the first `shared` and before
// the last `tail`): one run of the shared leading words and one of the shared trailing words
// may go. Longest first, only those that fit.
function namesWithout(words: string[], shared: number, tail: number): string[] {
  const runs = (from: number, to: number) => {
    const out: Array<[number, number]> = [[0, 0]];
    for (let i = from; i < to; i++) for (let j = i + 1; j <= to; j++) out.push([i, j]);
    return out;
  };
  const names = new Set<string>();
  for (const [a, b] of runs(0, shared)) {
    for (const [c, d] of runs(words.length - tail, words.length)) {
      const kept = words.filter((_, i) => !(i >= a && i < b) && !(i >= c && i < d));
      if (kept.length) names.add(kept.join(" "));
    }
  }
  return [...names].filter((n) => n.length <= LABEL_MAX).sort((x, y) => y.length - x.length);
}

// Every setting's title, fitted to the label limit. Names cut to the same words ("Show
// Announcement Badge" and "Show Announcement Thread Badge") drop words they share instead, so
// each keeps what tells it apart ("Announcement Badge", "Announcement Thread").
function titlesOf(def: Record<string, EquiSettingDef>): Record<string, string> {
  const full: Record<string, string> = {};
  const titles: Record<string, string> = {};
  for (const [key, spec] of Object.entries(def)) {
    if (!spec) continue;
    full[key] = fullName(key, spec);
    titles[key] = fitLabel(full[key]);
  }
  const groups = new Map<string, string[]>();
  for (const [key, title] of Object.entries(titles)) groups.set(title, [...(groups.get(title) ?? []), key]);
  const used = new Set([...groups].filter(([, keys]) => keys.length === 1).map(([title]) => title));
  for (const keys of groups.values()) {
    if (keys.length < 2) continue;
    const split = keys.map((key) => full[key].split(" "));
    const shortest = Math.min(...split.map((w) => w.length));
    let shared = 0;
    while (shared < shortest && split.every((w) => w[shared] === split[0][shared])) shared++;
    let tail = 0;
    while (tail < shortest - shared && split.every((w) => w[w.length - 1 - tail] === split[0][split[0].length - 1 - tail])) tail++;
    keys.forEach((key, at) => {
      const pick = namesWithout(split[at], shared, tail).find((name) => !used.has(name));
      if (pick) {
        titles[key] = pick;
        used.add(pick);
      }
    });
  }
  // Still the same words: number them, as a last resort.
  const seen = new Map<string, number>();
  for (const key of Object.keys(titles)) {
    const n = (seen.get(titles[key]) ?? 0) + 1;
    seen.set(titles[key], n);
    if (n > 1) titles[key] = `${fitLabel(titles[key], LABEL_MAX - 1 - String(n).length)} ${n}`;
  }
  return titles;
}

// The description stays whole under the title, led by the full name when the title is shorter.
function describe(key: string, s: EquiSettingDef, title: string): string | undefined {
  const name = fullName(key, s);
  const text = typeof s.description === "string" && s.description.trim() ? s.description.trim() : undefined;
  if (title === name) return text;
  return text ? `${name}: ${text}` : name;
}

function toPhoenixSpec(key: string, s: EquiSettingDef, title: string): Record<string, unknown> | null {
  const description = describe(key, s, title);
  switch (s.type) {
    case OptionType.BOOLEAN:
      return { type: "switch", title, description, default: Boolean(s.default ?? false) };
    // A BIGINT is a Discord ID most of the time: a pu number is an f64 and rounds a snowflake,
    // so it is kept as text and handed back to the plugin as a BigInt (see bigintOf).
    case OptionType.BIGINT:
      return { type: "text", title, description, default: s.default == null ? "" : String(s.default) };
    case OptionType.NUMBER:
    case OptionType.SLIDER:
      return { type: "number", title, description, default: Number(s.default ?? 0) };
    case OptionType.STRING:
      return { type: "text", title, description, default: String(s.default ?? "") };
    case OptionType.SELECT: {
      const options = (s.options ?? []).map((o) => ({ value: String(o.value), label: o.label }));
      const def = defaultOf(s) ?? options[0]?.value;
      return { type: "select", title, description, options, default: def === undefined ? undefined : String(def) };
    }
    // COMPONENT / CUSTOM have no Phoenix equivalent; skipped so the page still builds.
    default:
      return null;
  }
}

// A BIGINT setting's saved text as Equicord's BigInt, or undefined when it is empty or not a
// whole number (the declared default is used then).
function bigintOf(v: unknown): bigint | undefined {
  if (typeof v === "bigint") return v;
  if (typeof v === "number") return Number.isInteger(v) ? BigInt(v) : undefined;
  if (typeof v !== "string" || !v.trim()) return undefined;
  try {
    return BigInt(v.trim());
  } catch {
    return undefined;
  }
}

// What pu needs beyond the control: a setting the plugin reads only in start() reloads it when
// the user changes it, and `onPage` hears about changes made on the page when something needs
// them (the plugin's onChange, an isValid rule, a hidden() rule that may now answer otherwise).
function withChangeHooks(spec: Record<string, unknown>, s: EquiSettingDef, onPage: (() => void) | null): Record<string, unknown> {
  if (s.restartNeeded && !onlyForDesktopUi(s)) spec.restart = true;
  if (onPage) spec.onChange = onPage;
  return spec;
}

// Equicord's isValid answer: true, false ("Invalid input"), or the reason as text.
function invalidReason(answer: unknown): string | null {
  if (typeof answer === "string") return answer;
  return answer === false ? "Invalid input" : null;
}

// A setting's dynamic `hidden` rule, without running it: a function (asked with the settings as
// `this`) or a getter. Equicord reads `setting.hidden` on every render, so a getter may use the
// plugin's settings (`get hidden() { return !settings.store.x; }`), which are not assigned yet
// while definePluginSettings runs. Null when `hidden` is a plain value.
function hiddenRule(spec: EquiSettingDef | undefined): ((settings: unknown) => unknown) | null {
  if (!spec || typeof spec !== "object") return null;
  const own = Object.getOwnPropertyDescriptor(spec, "hidden");
  if (own?.get) {
    const get = own.get;
    return () => get.call(spec);
  }
  const value = own ? own.value : (spec as { hidden?: unknown }).hidden;
  return typeof value === "function" ? (settings) => (value as (this: unknown) => unknown).call(settings) : null;
}

const isPlain = (v: unknown): v is object => {
  if (!v || typeof v !== "object") return false;
  const proto = Object.getPrototypeOf(v);
  return Array.isArray(v) || proto === Object.prototype || proto === null;
};

export interface PluginSettings<S> {
  store: Record<string, unknown>;
  def: S;
  plain: Record<string, unknown>;
  pluginName: string;
  use(): Record<string, unknown>;
  withPrivateSettings<T>(): PluginSettings<S> & { store: Record<string, unknown> & T };
}

// pu keeps ONE settings definition per plugin file (a second define replaces the first), but a
// built Equicord plugin can link sibling plugins' real source, each with its own
// definePluginSettings. So a definition starts as a local store over its declared defaults,
// and only the plugin's own one (its definePlugin's `settings`, see bindPluginSettings) is
// handed to phoenix.settings.define and shown on its page. That matches Equicord: a sibling's
// helpers read the sibling's settings, which nobody has set here, so they get its defaults.
const binders = new WeakMap<object, () => void>();
const created: object[] = [];
let bound = false;

export function definePluginSettings<S extends Record<string, EquiSettingDef>>(
  def: S,
  checks?: Record<string, Record<string, unknown> | undefined>,
): PluginSettings<S> {
  // Equicord's SettingsChecks: function-valued hidden/disabled/isValid rules kept apart from the
  // definition for typing, merged into it before anything reads it.
  if (checks && typeof checks === "object") {
    for (const [key, check] of Object.entries(checks)) {
      if (def[key] && check && typeof check === "object") Object.assign(def[key], check);
    }
  }
  const dynamicHidden = Object.values(def).some((spec) => hiddenRule(spec) !== null);
  const schema: Record<string, Record<string, unknown>> = {};
  const titles = titlesOf(def);
  for (const [key, spec] of Object.entries(def)) {
    const ph = toPhoenixSpec(key, spec, titles[key] ?? key);
    if (!ph) continue;
    const needsPage = dynamicHidden || typeof spec.onChange === "function" || typeof spec.isValid === "function";
    schema[key] = withChangeHooks(ph, spec, needsPage ? () => pageChanged(key) : null);
  }
  const customKeys = Object.keys(def).filter((key) => def[key]?.type === OptionType.CUSTOM);
  // Set once the definition is bound: only the plugin's own settings are saved.
  let persist = false;

  // Declared defaults, plus writes to keys the host does not own (COMPONENT/CUSTOM ones, or
  // any key before the definition is bound).
  const local: Record<string, unknown> = {};
  for (const [key, spec] of Object.entries(def)) local[key] = defaultOf(spec);
  // pu keeps a select's choice as text; Equicord hands back the option's own value (a number
  // or boolean too), so the text is mapped back to it.
  const selectValues = new Map<string, Map<string, unknown>>();
  for (const [key, spec] of Object.entries(def)) {
    if (spec?.type === OptionType.SELECT && key in schema) {
      selectValues.set(key, new Map((spec.options ?? []).map((o) => [String(o.value), o.value])));
    }
  }
  const bigintKeys = new Set(Object.keys(def).filter((key) => def[key]?.type === OptionType.BIGINT && key in schema));
  // pu keeps a BIGINT as text: a bigint (or number) the plugin writes is saved as its digits.
  const toHost = (key: string, value: unknown): unknown =>
    bigintKeys.has(key) && (typeof value === "bigint" || typeof value === "number") ? String(value) : value;
  let host: Record<string, unknown> | null = null;

  const saveCustom = () => {
    if (!persist || !customKeys.length) return;
    const out: Record<string, unknown> = {};
    for (const key of customKeys) if (local[key] !== undefined) out[key] = local[key];
    try {
      phoenix.storage.set(CUSTOM_KEY, JSON.parse(JSON.stringify(out)));
    } catch (e) {
      phoenix.log.warn("settings: could not save:", String(e));
    }
  };

  // Equicord calls a setting's onChange for every change, the plugin's own writes included
  // (nested ones too). A change its onChange makes to the same key does not call it again.
  const changing = new Set<string>();
  function changed(key: string) {
    if (api.pluginName && !changing.has(key)) notifyListeners(`plugins.${api.pluginName}.${key}`, store[key]);
    const onChange = def[key]?.onChange;
    if (typeof onChange !== "function" || changing.has(key)) return;
    changing.add(key);
    try {
      onChange.call(def[key], store[key]);
    } catch (e) {
      phoenix.log.warn(`settings.${key}: onChange failed:`, String(e));
    } finally {
      changing.delete(key);
    }
  }

  // One nested change is often several writes (a push sets an index and the length): onChange
  // hears them once, after the code that made them.
  const soon = new Set<string>();
  function changedSoon(key: string) {
    if (typeof def[key]?.onChange !== "function" || soon.has(key)) return;
    soon.add(key);
    Promise.resolve().then(() => {
      soon.delete(key);
      changed(key);
    });
  }

  // A CUSTOM value is read back through a proxy, so `store.tagsList[name] = tag` (or a push)
  // is saved too, as Equicord's SettingsStore does. One proxy per object keeps identity.
  const proxies = new WeakMap<object, object>();
  function tracked(value: unknown, key: string): unknown {
    if (!isPlain(value)) return value;
    let proxy = proxies.get(value);
    if (!proxy) {
      const after = (ok: boolean) => {
        if (ok) {
          saveCustom();
          changedSoon(key);
        }
        return ok;
      };
      proxy = new Proxy(value, {
        get: (t, p) => (typeof p === "string" ? tracked(Reflect.get(t, p), key) : Reflect.get(t, p)),
        set: (t, p, v) => after(Reflect.set(t, p, v)),
        deleteProperty: (t, p) => after(Reflect.deleteProperty(t, p)),
        defineProperty: (t, p, d) => after(Reflect.defineProperty(t, p, d)),
      });
      proxies.set(value, proxy);
    }
    return proxy;
  }
  const isCustom = (prop: string) => customKeys.includes(prop);

  const store: Record<string, unknown> = new Proxy(local, {
    get(target, prop) {
      if (typeof prop !== "string") return Reflect.get(target, prop);
      if (isCustom(prop)) return tracked(target[prop], prop);
      if (host && prop in schema) {
        // The host answers undefined for a key it lost or never had: use the default then.
        const v = host[prop];
        if (bigintKeys.has(prop)) {
          const b = bigintOf(v);
          if (b !== undefined) return b;
        } else if (v !== undefined) {
          const values = selectValues.get(prop);
          return values && typeof v === "string" && values.has(v) ? values.get(v) : v;
        }
      }
      return target[prop];
    },
    set(target, prop, value) {
      // A write to a key on the plugin's page saves it there, as Equicord persists it.
      if (typeof prop === "string" && host && prop in schema) host[prop] = toHost(prop, value);
      const ok = Reflect.set(target, prop, value);
      if (typeof prop === "string" && ok && (prop in schema || isCustom(prop))) {
        if (isCustom(prop)) saveCustom();
        // The plugin's own writes are not checked by isValid, as in Equicord.
        if (prop in accepted) accepted[prop] = store[prop];
        changed(prop);
        refreshHidden();
      }
      return ok;
    },
    has: (target, prop) => prop in target || (typeof prop === "string" && prop in schema),
  });

  const api: PluginSettings<S> = {
    store,
    def,
    plain: local,
    pluginName: "",
    use: () => store,
    withPrivateSettings: () => api as never,
  };
  // Equicord asks a dynamic hidden on every render. Here it is asked when the definition
  // is bound and again after every change, and the page is defined again when an answer flips.
  const hiddenNow = (key: string): boolean => {
    if (onlyForDesktopUi(def[key])) return true;
    const rule = hiddenRule(def[key]);
    if (!rule) return Boolean(def[key]?.hidden);
    try {
      return Boolean(rule(api));
    } catch (e) {
      phoenix.log.warn(`settings.${key}: its hidden check failed:`, String(e));
      return false;
    }
  };
  const applyHidden = (): boolean => {
    let flipped = false;
    for (const key of Object.keys(schema)) {
      if (!def[key] || !("hidden" in def[key])) continue;
      const on = hiddenNow(key);
      if (on === Boolean(schema[key].hidden)) continue;
      if (on) schema[key].hidden = true;
      else delete schema[key].hidden;
      flipped = true;
    }
    return flipped;
  };
  let refreshing = false;
  function refreshHidden() {
    if (!host || !dynamicHidden || refreshing) return;
    refreshing = true;
    try {
      if (applyHidden()) host = phoenix.settings.define(schema as never) as Record<string, unknown>;
    } finally {
      refreshing = false;
    }
  }

  // The last value of each isValid-checked setting that passed, put back when the user picks one
  // its rule refuses (pu saves a page change before telling the plugin).
  const accepted: Record<string, unknown> = {};
  function pageChanged(key: string) {
    const isValid = def[key]?.isValid;
    if (typeof isValid === "function") {
      let reason: string | null = null;
      try {
        reason = invalidReason((isValid as (this: unknown, v: unknown) => unknown).call(api, store[key]));
      } catch (e) {
        phoenix.log.warn(`settings.${key}: its isValid check failed:`, String(e));
      }
      if (reason !== null) {
        if (host) host[key] = toHost(key, accepted[key]);
        const title = titles[key] ?? key;
        try {
          phoenix.ui.toast(`Not saved. ${title}: ${reason}`.slice(0, 200));
        } catch (e) {
          phoenix.log.warn(`settings.${key}: could not show why it was not saved:`, String(e));
        }
        return;
      }
      accepted[key] = store[key];
    }
    changed(key);
    refreshHidden();
  }

  binders.set(api, () => {
    if (customKeys.length) {
      try {
        const saved = phoenix.storage.get<Record<string, unknown>>(CUSTOM_KEY);
        if (saved && typeof saved === "object") {
          for (const key of customKeys) if (saved[key] !== undefined) local[key] = saved[key];
        }
      } catch (e) {
        phoenix.log.warn("settings: could not read the saved ones:", String(e));
      }
      persist = true;
    }
    if (!Object.keys(schema).length) return;
    // Equicord's `hidden` (PluginManager.isSettingHidden): internal state the plugin keeps in its
    // settings, or fields that only matter for another choice, not drawn on its page. pu still
    // stores them, so they are defined with a flag. A function is asked with the saved values in
    // reach, as `this` = the settings, so after the first define.
    for (const key of Object.keys(schema)) {
      if (onlyForDesktopUi(def[key]) || (def[key] && !hiddenRule(def[key]) && def[key].hidden)) schema[key].hidden = true;
    }
    host = phoenix.settings.define(schema as never) as Record<string, unknown>;
    for (const key of Object.keys(schema)) if (typeof def[key]?.isValid === "function") accepted[key] = store[key];
    if (dynamicHidden && applyHidden()) host = phoenix.settings.define(schema as never) as Record<string, unknown>;
  });
  created.push(api);
  return api;
}

/**
 * Puts the plugin's own settings on its page: `settings` from its definePlugin when it is a
 * definition made here, else the only definition when there is exactly one. Once per bundle.
 * `name` is the plugin's name, which Settings.plugins.<name> answers with these settings.
 */
export function bindPluginSettings(settings: unknown, name?: unknown): void {
  if (bound) return;
  bound = true;
  if (typeof name === "string" && name) {
    ownName = name;
    views.delete(name);
  }
  const own = settings && typeof settings === "object" && binders.has(settings) ? settings : created.length === 1 ? created[0] : undefined;
  if (own) {
    ownSettings = own as PluginSettings<unknown>;
    if (ownName) ownSettings.pluginName = ownName;
    binders.get(own)?.();
  }
}

/**
 * Names the definitions of every definePlugin the bundle ran (sibling plugins linked as
 * source too), so Settings.plugins.<Sibling> answers with that sibling's own settings.
 */
export function namePluginSettings(defs: ReadonlyArray<Record<string, unknown>>): void {
  for (const d of defs) {
    const name = d?.name;
    const settings = d?.settings;
    if (typeof name !== "string" || !name || !settings || typeof settings !== "object" || !binders.has(settings)) continue;
    const api = settings as PluginSettings<unknown>;
    if (!api.pluginName) api.pluginName = name;
    if (siblings.has(name)) continue;
    siblings.set(name, api);
    views.delete(name);
  }
}

// Equicord's global Settings (Settings.plugins.<Name>.<key>). Each built plugin is its own pu
// plugin and cannot see the others, so: the plugin's own name answers its live settings with
// enabled: true, a sibling linked as source answers its definition (defaults, enabled: false),
// and any other plugin is off ({ enabled: false }), as Equicord answers a plugin it does not
// have. The rest are Equicord's defaults, kept in memory only.
let ownName = "";
let ownSettings: PluginSettings<unknown> | undefined;
const siblings = new Map<string, PluginSettings<unknown>>();
const views = new Map<string, Record<string, unknown>>();

function pluginView(store: Record<string, unknown> | null, enabled: boolean): Record<string, unknown> {
  const extra: Record<string, unknown> = {};
  const has = (p: string) => p === "enabled" || (!!store && p in store) || p in extra;
  const read = (p: string) => (p === "enabled" ? enabled : store && p in store ? store[p] : extra[p]);
  const keys = () => [...new Set(["enabled", ...(store ? Object.keys(store) : []), ...Object.keys(extra)])];
  return new Proxy({} as Record<string, unknown>, {
    get: (_t, p) => (typeof p === "string" ? read(p) : undefined),
    set(_t, p, v) {
      if (p === "enabled" || typeof p !== "string") return true;
      if (store && p in store) store[p] = v;
      else extra[p] = v;
      return true;
    },
    deleteProperty(_t, p) {
      if (typeof p === "string") delete extra[p];
      return true;
    },
    has: (_t, p) => typeof p === "string" && has(p),
    ownKeys: () => keys(),
    getOwnPropertyDescriptor: (_t, p) =>
      typeof p === "string" && has(p) ? { value: read(p), enumerable: true, configurable: true, writable: true } : undefined,
  });
}

const isKnown = (name: string) => (!!ownName && name === ownName) || siblings.has(name);

function pluginEntry(name: string): Record<string, unknown> {
  const own = !!ownName && name === ownName;
  const key = own ? "\u0000own" : name;
  let view = views.get(key);
  if (!view) {
    const api = own ? ownSettings : siblings.get(name);
    view = pluginView(api ? api.store : null, own);
    views.set(key, view);
  }
  return view;
}

const pluginsView = new Proxy({} as Record<string, Record<string, unknown>>, {
  get: (_t, p) => (typeof p === "string" ? pluginEntry(p) : undefined),
  set: () => true,
  deleteProperty: () => true,
  has: (_t, p) => typeof p === "string" && isKnown(p),
  ownKeys: () => [...new Set([...(ownName ? [ownName] : []), ...siblings.keys()])],
  getOwnPropertyDescriptor: (_t, p) =>
    typeof p === "string" && isKnown(p) ? { value: pluginEntry(p), enumerable: true, configurable: true, writable: true } : undefined,
});

export const Settings: Record<string, unknown> & { plugins: Record<string, Record<string, unknown>> } = {
  autoUpdate: false,
  autoUpdateNotification: false,
  useQuickCss: false,
  eagerPatches: false,
  enableBackgroundRendering: false,
  enabledThemes: [],
  enabledThemeLinks: [],
  enableOnlineThemes: false,
  pinnedThemes: [],
  themeNames: {},
  themeActivationModes: {},
  enableReactDevtools: false,
  themeLinks: [],
  mainWindowFrameless: false,
  frameless: false,
  noRoundCorners: false,
  transparent: false,
  winCtrlQ: false,
  macosVibrancyStyle: undefined,
  windowsMaterial: "none",
  disableMinSize: false,
  nativeTitleBar: false,
  plugins: pluginsView,
  uiElements: { chatBarButtons: {}, messagePopoverButtons: {} },
  notifications: { timeout: 5000, position: "bottom-right", useNative: "not-focused", missed: true, logLimit: 50 },
  cloud: { authenticated: false, url: "", settingsSync: false, settingsSyncVersion: 0 },
};
export const PlainSettings = Settings;

// Change listeners on "plugins.<Name>.<key>" paths (and prefixes of them) hear the plugin's
// own settings change, from its page or from its code. Nothing else here ever changes.
type Listener = (value: unknown, path: string) => void;
const pathListeners = new Map<string, Set<Listener>>();
const prefixListeners = new Map<string, Set<Listener>>();
const globalListeners = new Set<Listener>();
function addTo(m: Map<string, Set<Listener>>, path: unknown, fn: unknown) {
  if (typeof path !== "string" || typeof fn !== "function") return;
  let set = m.get(path);
  if (!set) m.set(path, (set = new Set()));
  set.add(fn as Listener);
}

function notifyListeners(path: string, value: unknown) {
  const heard: Listener[] = [...(pathListeners.get(path) ?? []), ...globalListeners];
  for (const [prefix, set] of prefixListeners) if (path === prefix || path.startsWith(prefix + ".")) heard.push(...set);
  for (const fn of heard) {
    try {
      fn(value, path);
    } catch (e) {
      phoenix.log.warn(`settings: a change listener for ${path} failed:`, String(e));
    }
  }
}

export const SettingsStore = {
  store: Settings,
  plain: Settings,
  addChangeListener: (path: string, fn: Listener) => addTo(pathListeners, path, fn),
  removeChangeListener: (path: string, fn: Listener) => void pathListeners.get(path)?.delete(fn),
  addPrefixChangeListener: (path: string, fn: Listener) => addTo(prefixListeners, path, fn),
  removePrefixChangeListener: (path: string, fn: Listener) => void prefixListeners.get(path)?.delete(fn),
  addGlobalChangeListener: (fn: Listener) => void (typeof fn === "function" && globalListeners.add(fn)),
  removeGlobalChangeListener: (fn: Listener) => void globalListeners.delete(fn),
  markAsChanged: () => {},
};

// Equicord's hook re-renders on a change; nothing the shim draws re-renders, so it is the store.
export function useSettings(_paths?: string[]) {
  return Settings;
}

// Equicord renames old setting keys on load; Phoenix stores settings per plugin file, so there
// is nothing to migrate.
export function migratePluginSettings(_name: string, ..._oldNames: string[]) {}

// Equicord renames one setting key in place. pu keys a plugin's settings by the names its
// current definition declares, so an old key has no stored value to carry over.
export function migratePluginSetting(_pluginName: string, _newSetting: string, _oldSetting: string) {}

// Equicord folds an old plugin into a setting of its successor when the old one was enabled;
// no old Equicord plugin state exists on the phone.
export function migratePluginToSettings(_deleteOld: boolean, _newName: string, _oldName: string, ..._settingNames: string[]) {}

// Equicord's other one-time moves between plugins' settings: nothing to carry over here either.
export function migrateSettingToPlugin(_newName: string, _oldName: string, _settingName: string) {}
export function migrateSettingsFromPlugin(_newPlugin: string, _oldPlugin: string, ..._settings: string[]) {}
export function migrateOldSettingToNewPlugin(_newPlugin: string, _newSetting: string, _oldPlugin: string, _oldSetting: string) {}
