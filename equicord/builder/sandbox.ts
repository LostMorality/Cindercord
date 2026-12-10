// SPDX-License-Identifier: GPL-3.0-or-later
// The dry run: evaluates a fetched module graph against an allow-list sandbox, to prove it
// links and to read the definition. Only names known to be pure (data, React stubs, read-only
// store getters over empty caches, pure helpers) come from the real shims; side-effecting
// names are recorders or blocked no-ops, and every other name falls through to the inert
// catch-all stub. definePlugin only records (start() is never called here), settings are a
// local store, and nothing can add a hook, send or edit a message, dispatch, toast, open a
// dialog, write storage or call Discord's API. fetch and timers are blocked/sandboxed module
// parameters. Shared by the builder and the speedproof demo.

import * as typesNs from "../shim/index";
import * as constantsNs from "../shim/constants";
import * as loggerNs from "../shim/logger";
import * as utilNs from "../shim/util";
import * as commandsNs from "../shim/commands";
import * as storesNs from "../shim/stores";
import * as reactNs from "../shim/react";
import * as errorBoundaryNs from "../shim/errorBoundary";
import * as menuNs from "../shim/menu";
import * as uiNs from "../shim/ui";
import * as notifyNs from "../shim/notify";
import * as badgesNs from "../shim/badges";
import * as discordUtilsNs from "../shim/discordUtils";
import * as userSettingsNs from "../shim/userSettings";
import * as componentsNs from "../shim/components";
import { FluxStore } from "../shim/flux";
import { SnowflakeUtils } from "../shim/rest";
import { locals } from "../shim/locals";
import { pickDefinition } from "../shim/define";
import type { Graph } from "./graph";
import { errText } from "./graph";
import { makeVencordNative } from "../shim/native";
import { DEFINE_LITERALS, DEFINE_STUBS, MODULE_PARAMS, NATIVE_PARAM, finishStarExports, wrapBody } from "./transpile";

// The two CommonJS shims come in with require(): their exports claim __esModule without a
// default, so an ES import would hand back an empty namespace.
declare const require: (path: string) => unknown;
const webpackCjs = require("../shim/webpack.js") as Record<string, unknown>;
export const stubCjs = require("../shim/_stub.js") as Record<string, unknown>;

type Ns = Record<string, unknown>;
export type Log = (msg: string) => void;

// Zero-delay timers one dry run may queue before it is treated as a polling loop.
const MAX_DEFERRALS = 10000;

/**
 * Timers for one dry run: delayed timers are dropped, zero-delay ones are capped, and once
 * `closed()` is true (the dry run is over and checked) queued ones no longer run.
 */
export function sandboxTimers(log: Log, closed: () => boolean = () => false) {
  let deferrals = 0;
  let droppedLogged = false;
  const setTimeout = (fn: unknown, delay?: unknown): number => {
    if (typeof fn !== "function" || closed()) return 0;
    if (typeof delay === "number" && delay > 0) {
      if (!droppedLogged) {
        droppedLogged = true;
        log(`dry run: dropped a ${Math.round(delay)}ms timer (no real timers in the sandbox)`);
      }
      return 0;
    }
    if (++deferrals > MAX_DEFERRALS) throw new Error(`more than ${MAX_DEFERRALS} zero-delay timers: the plugin is polling`);
    Promise.resolve().then(() => {
      if (closed()) return;
      try {
        (fn as () => void)();
      } catch (e) {
        log(`dry run: timer callback threw: ${errText(e)}`);
      }
    });
    return 0;
  };
  return {
    setTimeout,
    clearTimeout: () => {},
    setInterval: () => 0,
    clearInterval: () => {},
    sleep: (delay: number) => new Promise<void>((r) => setTimeout(r, delay)),
  };
}

function pick(ns: Ns, names: string[]): Ns {
  const out: Ns = {};
  for (const n of names) if (n in ns) out[n] = ns[n];
  return out;
}

// Names that are not on a module's list fall back to the catch-all stub, like a lenient
// esbuild: a plugin that imports a helper we never mapped still links.
export function asModule(own: Ns, defaultExport?: unknown): Ns {
  const t: Ns = { ...own };
  if (defaultExport !== undefined) t.default = defaultExport;
  else if (!("default" in t)) t.default = t;
  return new Proxy(t, {
    get(target, key) {
      if (key === "__esModule") return true;
      if (typeof key === "symbol" || key === "then") return undefined;
      if (key in target) return target[key];
      return stubCjs[key];
    },
    has: () => true,
  });
}

export interface Captured {
  defs: Ns[];
  blocked: number;
  /** migratePluginSettings(name, ...oldNames) calls: the names a plugin had before. */
  migrations: { name: string; old: string[] }[];
}

/** The most former names a build reports. */
const MAX_FORMERLY = 20;

const STORE_NAMES = [
  "UserStore", "ChannelStore", "GuildStore", "SelectedChannelStore", "SelectedGuildStore",
  "RelationshipStore", "GuildMemberStore", "MessageStore", "PermissionStore", "PresenceStore",
  "SpotifyStore", "VoiceStateStore", "UserGuildSettingsStore", "EmojiStore", "WindowStore",
  "PendingReplyStore", "UserAffinitiesStore", "UserProfileStore", "PermissionsBits", "Channel",
];
// Pure names of the UI shims (markers, components, enums, read-only helpers). Everything that
// registers UI, shows something or talks to Discord is a no-op or blocked in the dry run.
const COMPONENT_NAMES = [
  "Text", "BaseText", "Heading", "Paragraph", "Span", "Divider", "ErrorCard", "Card", "Flex", "Grid", "Notice", "Link",
  "CodeBlock", "InlineCode", "ExpandableSection", "Button", "LinkButton", "TextButton", "Clickable", "Switch", "FormSwitch",
  "TextInput", "TextArea", "Select", "SearchableSelect", "Slider", "Checkbox", "RadioGroup", "Tooltip", "TooltipContainer",
  "Forms", "ModalRoot", "ModalHeader", "ModalContent", "ModalFooter", "ModalCloseButton", "ModalSize", "ModalTransitionState",
  "Margins", "ErrorBoundary",
];
const HOOK_NAMES = ["useState", "useEffect", "useRef", "useMemo", "useCallback", "useLayoutEffect", "useReducer"];

export function sandboxRegistry(cap: Captured, log: Log, sleep: (ms: number) => Promise<void>): Record<string, Ns> {
  const blocked = (label: string) =>
    function () {
      cap.blocked++;
      if (cap.blocked <= 3) log(`dry run: blocked ${label}()`);
      return undefined;
    };
  const blockedAsync = (label: string) => {
    const f = blocked(label);
    return (...a: unknown[]) => {
      (f as (...args: unknown[]) => unknown)(...a);
      return Promise.resolve({ ok: false, status: 0, body: undefined, text: () => "", json: () => null });
    };
  };
  const blockedObject = (label: string) =>
    new Proxy({}, { get: (_t, k) => (typeof k === "string" && k !== "then" ? blockedAsync(`${label}.${k}`) : undefined) });

  const definePlugin = (def: Ns) => {
    cap.defs.push(def);
    return def;
  };

  // definePluginSettings without phoenix.settings.define: a store over the declared defaults.
  function definePluginSettings(def: Record<string, Ns>) {
    const values: Ns = {};
    for (const [k, s] of Object.entries(def ?? {})) values[k] = s?.default;
    const store = new Proxy(values, {
      get: (t, k: string) => t[k],
      set: (t, k: string, v) => {
        t[k] = v;
        return true;
      },
    });
    const api: Ns = { store, def, plain: values, use: () => store };
    api.withPrivateSettings = () => api;
    return api;
  }

  const noop = () => () => {};
  const T = typesNs as Ns;
  const types = asModule(
    { ...pick(T, ["Devs", "EquicordDevs", "OptionType", "Logger", "makeRange"]), definePlugin, definePluginSettings, onCleanup: () => {} },
    definePlugin,
  );
  // Recorded, not run: Equicord renames a plugin by calling this with its old names, which pu
  // uses to tell a build installed under an old name from a different plugin.
  const migratePluginSettings = (name: unknown, ...old: unknown[]) => {
    if (typeof name !== "string" || cap.migrations.length >= MAX_FORMERLY) return;
    cap.migrations.push({ name, old: old.filter((o): o is string => typeof o === "string" && !!o.trim()) });
  };
  // Equicord's global Settings: nothing is enabled in the dry run, and a plugin's settings are
  // its definition's defaults (a definition this build recorded), as in the shim.
  const pluginsView = new Proxy({} as Ns, {
    get(_t, k) {
      if (typeof k !== "string") return undefined;
      const d = cap.defs.find((x) => x?.name === k);
      const store = ((d?.settings as Ns | undefined)?.store ?? {}) as Ns;
      return new Proxy({} as Ns, {
        get: (_s, p) => (p === "enabled" ? false : typeof p === "string" ? store[p] : undefined),
        set: () => true,
      });
    },
    set: () => true,
  });
  const globalSettings: Ns = {
    plugins: pluginsView,
    uiElements: { chatBarButtons: {}, messagePopoverButtons: {} },
    notifications: { timeout: 5000, position: "bottom-right", useNative: "not-focused", missed: true, logLimit: 50 },
    cloud: { authenticated: false, url: "", settingsSync: false, settingsSyncVersion: 0 },
    enabledThemes: [],
    themeLinks: [],
  };
  const settings = asModule({
    definePluginSettings,
    migratePluginSettings,
    migratePluginSetting: () => {},
    migratePluginToSettings: () => {},
    migrateSettingToPlugin: () => {},
    migrateSettingsFromPlugin: () => {},
    migrateOldSettingToNewPlugin: () => {},
    Settings: globalSettings,
    PlainSettings: globalSettings,
    useSettings: () => globalSettings,
    SettingsStore: {
      store: globalSettings,
      plain: globalSettings,
      addChangeListener: () => {},
      removeChangeListener: () => {},
      addPrefixChangeListener: () => {},
      removePrefixChangeListener: () => {},
      addGlobalChangeListener: () => {},
      removeGlobalChangeListener: () => {},
      markAsChanged: () => {},
    },
  });
  // Nothing has started in the dry run, so no plugin is enabled.
  const pluginManager = asModule({ isPluginEnabled: () => false, isPluginRequired: () => false, plugins: {} });
  const messageEvents = asModule({
    addPreSendListener: (l: unknown) => l,
    addMessagePreSendListener: (l: unknown) => l,
    addPreEditListener: (l: unknown) => l,
    addMessagePreEditListener: (l: unknown) => l,
    removePreSendListener: () => true,
    removeMessagePreSendListener: () => true,
    removePreEditListener: () => true,
    removeMessagePreEditListener: () => true,
    addClickListener: noop,
    addMessageClickListener: noop,
    removeClickListener: () => {},
    removeMessageClickListener: () => {},
  });
  const commands = asModule({
    ...pick(commandsNs as Ns, [
      "findOption", "OptionalMessageOption", "RequiredMessageOption",
      "ApplicationCommandOptionType", "ApplicationCommandInputType",
    ]),
    registerCommand: noop,
    unregisterCommand: () => {},
    sendBotMessage: blocked("sendBotMessage"),
  });

  const dryFlux = {
    subscribe: () => {},
    unsubscribe: () => {},
    dispatch: blockedAsync("FluxDispatcher.dispatch"),
    dispatchToLastSubscribed: () => Promise.resolve(),
    isDispatching: () => false,
    wait: (cb: () => void) => cb(),
    addInterceptor: () => {},
  };
  const React = (reactNs as Ns).React as Ns;
  const C = componentsNs as Ns;
  const common = asModule({
    ...pick(storesNs as Ns, STORE_NAMES),
    ...Object.fromEntries(HOOK_NAMES.map((h) => [h, React[h]])),
    React,
    FluxDispatcher: dryFlux,
    Flux: { Dispatcher: class { subscribe = dryFlux.subscribe; unsubscribe = dryFlux.unsubscribe; dispatch = dryFlux.dispatch; }, Store: FluxStore },
    RestAPI: blockedObject("RestAPI"),
    MessageActions: blockedObject("MessageActions"),
    SnowflakeUtils,
    Toasts: { show: blocked("Toasts.show"), pop: () => {}, Type: {}, genId: () => "0" },
    showToast: blocked("showToast"),
    Alerts: { show: blocked("Alerts.show"), close: () => {} },
    Clipboard: { copy: blocked("Clipboard.copy"), SUPPORTS_COPY: false },
    useStateFromStores: <V>(_s: unknown[], getter: () => V): V => getter(),
    ...pick(C, COMPONENT_NAMES),
    Menu: (menuNs as Ns).Menu,
    ContextMenuApi: { openContextMenu: blocked("ContextMenuApi.openContextMenu"), closeContextMenu: () => {} },
    Parser: { parse: (t: unknown) => (typeof t === "string" ? t : ""), parseTopic: (t: unknown) => (typeof t === "string" ? t : "") },
    NavigationRouter: { transitionTo: blocked("NavigationRouter.transitionTo"), replaceWith: blocked("NavigationRouter.replaceWith"), back: () => {}, forward: () => {} },
    ChannelActionCreators: { getOrEnsurePrivateChannel: blockedAsync("ChannelActionCreators.getOrEnsurePrivateChannel") },
    DraftType: { ChannelMessage: 0, ThreadSettings: 1, FirstThreadMessage: 2, ApplicationLauncherCommand: 3, Poll: 4, SlashCommand: 5 },
    openModal: () => "",
    openModalLazy: () => Promise.resolve(""),
    closeModal: () => {},
    closeAllModals: () => {},
  });
  const reg = noop;
  const menu = asModule({
    Menu: (menuNs as Ns).Menu,
    findGroupChildrenByChildId: (menuNs as Ns).findGroupChildrenByChildId,
    addContextMenuPatch: () => {},
    removeContextMenuPatch: () => false,
    addGlobalContextMenuPatch: () => {},
    removeGlobalContextMenuPatch: () => false,
    ContextMenuApi: { openContextMenu: blocked("ContextMenuApi.openContextMenu"), openContextMenuLazy: blocked("ContextMenuApi.openContextMenuLazy"), closeContextMenu: () => {} },
  });
  const U = uiNs as Ns;
  const ui = asModule({
    ...pick(U, ["ChatBarButton", "HeaderBarButton", "ChannelToolbarButton", "UserAreaButton", "ServerListRenderPosition"]),
    addMessagePopoverButton: reg, removeMessagePopoverButton: () => {},
    addChatBarButton: reg, removeChatBarButton: () => {}, addChatBarButtonWrapper: reg, removeChatBarButtonWrapper: () => {},
    addMessageAccessory: reg, removeMessageAccessory: () => {},
    addMessageDecoration: reg, removeMessageDecoration: () => {},
    addMemberListDecorator: reg, removeMemberListDecorator: () => {},
    addHeaderBarButton: reg, removeHeaderBarButton: () => {}, addChannelToolbarButton: reg, removeChannelToolbarButton: () => {},
    addUserAreaButton: reg, removeUserAreaButton: () => {},
    addServerListElement: reg, removeServerListElement: () => {},
  });
  const N = notifyNs as Ns;
  const notifyOwn: Ns = {
    ...pick(N, ["VENCORD_NOTICE_TYPE", "NoticeColors", "noticesQueue"]),
    showNotification: blockedAsync("showNotification"),
    requestPermission: () => Promise.resolve(false),
    showNotice: blocked("showNotice"),
    dismissNotice: () => {},
    popNotice: () => {},
    nextNotice: () => {},
    _renderNotice: () => null,
  };
  notifyOwn.Notifications = { showNotification: notifyOwn.showNotification, requestPermission: notifyOwn.requestPermission };
  const notify = asModule(notifyOwn);
  const badges = asModule({
    ...pick(badgesNs as Ns, ["BadgePosition", "BadgeRarity", "DirectoryBadge"]),
    addProfileBadge: () => {},
    removeProfileBadge: () => false,
    _getBadges: () => [],
  });
  const D = discordUtilsNs as Ns;
  const discordUtils = asModule({
    ...pick(D, ["getIntlMessage", "getIntlMessageFromHash", "getCurrentChannel", "getCurrentGuild", "Theme", "getTheme", "getUniqueUsername", "getGuildAcronym", "hasGuildFeature", "getCurrentUser"]),
    sendMessage: blockedAsync("sendMessage"),
    copyWithToast: blockedAsync("copyWithToast"),
    insertTextIntoChatInputBox: blocked("insertTextIntoChatInputBox"),
    openPrivateChannel: blocked("openPrivateChannel"),
    openUserProfile: blockedAsync("openUserProfile"),
    openInviteModal: blockedAsync("openInviteModal"),
    openImageModal: blocked("openImageModal"),
    openMediaModal: blocked("openMediaModal"),
    fetchUserProfile: blockedAsync("fetchUserProfile"),
    confirmAction: blockedAsync("confirmAction"),
    updateMessage: blocked("updateMessage"),
    openUrl: blocked("openUrl"),
    openDiscordPath: blocked("openDiscordPath"),
  });
  const userSettings = asModule({
    getUserSetting: (g: string, n: string) => ({ getSetting: () => undefined, useSetting: () => undefined, updateSetting: () => Promise.resolve(), userSettingsAPIGroup: g, userSettingsAPIName: n }),
    getUserSettingLazy: (g: string, n: string) => ({ getSetting: () => undefined, useSetting: () => undefined, updateSetting: () => Promise.resolve(), userSettingsAPIGroup: g, userSettingsAPIName: n }),
    UserSettings: {},
  });
  const modalOwn: Ns = { openModal: () => "", openModalLazy: () => Promise.resolve(""), closeModal: () => {}, closeAllModals: () => {} };
  const components = asModule({
    ...pick(C, COMPONENT_NAMES),
    ...modalOwn,
    Modal: { ...pick(C, ["ModalRoot", "ModalHeader", "ModalContent", "ModalFooter", "ModalCloseButton", "ModalSize", "ModalTransitionState"]), ...modalOwn },
  });

  const datastoreOwn: Ns = {
    get: () => Promise.resolve(undefined),
    set: () => Promise.resolve(),
    setMany: () => Promise.resolve(),
    del: () => Promise.resolve(),
    delMany: () => Promise.resolve(),
    clear: () => Promise.resolve(),
    keys: () => Promise.resolve([]),
    values: () => Promise.resolve([]),
    entries: () => Promise.resolve([]),
    getMany: (k: unknown[]) => Promise.resolve(Array.isArray(k) ? k.map(() => undefined) : []),
    update: () => Promise.resolve(),
    createStore: (db: unknown, store: unknown) => ({ __store: `${String(db)}/${String(store)}` }),
    promisifyRequest: () => Promise.resolve(undefined),
  };
  const datastore = asModule({ ...datastoreOwn, DataStore: datastoreOwn }, datastoreOwn);
  const util = asModule({ ...(utilNs as Ns), sleep });
  const react = asModule({ ...(reactNs as Ns) }, React);

  // Keyed by shim file name, exactly as aliases.mjs names them.
  return {
    "index.ts": types,
    "constants.ts": asModule({ ...(constantsNs as Ns) }),
    "logger.ts": asModule({ ...(loggerNs as Ns) }),
    "util.ts": util,
    "settings.ts": settings,
    "commands.ts": commands,
    "messageEvents.ts": messageEvents,
    "datastore.ts": datastore,
    "common.ts": common,
    "webpack.js": asModule({ ...(webpackCjs as Ns) }),
    "_stub.js": stubCjs as Ns,
    "react.ts": react,
    "pluginManager.ts": pluginManager,
    "errorBoundary.ts": asModule({ ...(errorBoundaryNs as Ns) }, (errorBoundaryNs as Ns).default),
    "menu.ts": menu,
    "ui.ts": ui,
    "notify.ts": notify,
    "badges.ts": badges,
    "discordUtils.ts": discordUtils,
    "userSettings.ts": userSettings,
    "components.ts": components,
  };
}

export type DryRun =
  | { ok: true; def: Ns; name: string; blocked: number; ms: number; formerly: string[] }
  | { ok: false; code: "link" | "no-plugin"; detail: string; ms: number };

/** The names `name` had before, from its migratePluginSettings calls: unique, at most 20. */
export function formerNames(cap: Captured, name: string): string[] {
  const out: string[] = [];
  for (const m of cap.migrations) {
    if (m.name !== name) continue;
    for (const old of m.old) {
      const clean = old.replace(/\s+/g, " ").trim().slice(0, 120);
      if (clean && clean !== name && !out.includes(clean) && out.length < MAX_FORMERLY) out.push(clean);
    }
  }
  return out;
}

export interface DryRunOptions {
  log: Log;
  /** fetch handed to the modules; blocked unless given (speedproof passes a real one) */
  fetch?: unknown;
  /** one host turn (pu's sleep(0)): the deferred work of the modules runs during it */
  pause?: () => Promise<void>;
}

function blockedFetch() {
  return Promise.resolve({
    ok: false,
    status: 0,
    url: "",
    headers: { get: () => null, has: () => false },
    text: async () => "",
    json: async () => null,
    arrayBuffer: async () => new ArrayBuffer(0),
  });
}

// The dry run must leave the realm's built-ins as it found them. pu gives every build a fresh
// realm of its own (js.rs), so nothing a module does there reaches the plugins; the guard
// below still fails a build that patches built-ins (an installed plugin would do the same at
// start, in the realm every plugin shares) and puts them back for the rest of the build. Every
// built-in reachable from the global object (each global object or function, its prototype,
// and the intrinsics with no global name) is snapshotted before the dry run and compared after
// it and its deferred work; anything a module added, replaced or re-parented is put back.
//
// The guard runs after untrusted code, so it only calls the intrinsics captured here, when the
// builder loads: a module that replaces Reflect.ownKeys or Object.prototype.hasOwnProperty
// cannot blind it (those replacements are themselves reported and put back). It walks arrays by
// index and builds strings with +, never through a method a module could have replaced.
const uncurry = Function.prototype.bind.bind(Function.prototype.call) as <A extends unknown[], R>(
  f: (...a: A) => R,
) => (self: unknown, ...a: A) => R;
const ownKeys = Reflect.ownKeys;
const getOwnDesc = Object.getOwnPropertyDescriptor;
const defineProp = Object.defineProperty;
const getProto = Object.getPrototypeOf;
const setProto = Object.setPrototypeOf;
const isExtensible = Object.isExtensible;
const sameValue = Object.is;
const hasOwn = uncurry(Object.prototype.hasOwnProperty as (k: PropertyKey) => boolean);
const symbolText = uncurry(Symbol.prototype.toString as () => string);
const Str = String;
const RealFunction = Function;

function keyText(key: PropertyKey): string {
  return typeof key === "symbol" ? symbolText(key) : Str(key);
}

function guardedObjects(): [string, object][] {
  const out: [string, object][] = [];
  const seen = new Set<object>();
  const add = (label: string, v: unknown) => {
    if ((typeof v !== "object" && typeof v !== "function") || v === null || seen.has(v as object)) return;
    seen.add(v as object);
    out.push([label, v as object]);
  };
  add("globalThis", globalThis);
  for (const key of ownKeys(globalThis)) {
    const d = getOwnDesc(globalThis, key);
    if (!d || !("value" in d)) continue;
    const name = keyText(key);
    add(name, d.value);
    if ((typeof d.value === "function" || typeof d.value === "object") && d.value !== null) {
      const proto = getOwnDesc(d.value, "prototype");
      if (proto && "value" in proto) add(`${name}.prototype`, proto.value);
    }
  }
  const intrinsics: [string, () => unknown][] = [
    ["GeneratorFunction", () => getProto(function* () {}).constructor],
    ["GeneratorFunction.prototype", () => getProto(function* () {})],
    ["Generator.prototype", () => getProto(function* () {}).prototype],
    ["AsyncFunction", () => getProto(async function () {}).constructor],
    ["AsyncFunction.prototype", () => getProto(async function () {})],
    ["AsyncGeneratorFunction", () => getProto(async function* () {}).constructor],
    ["AsyncGeneratorFunction.prototype", () => getProto(async function* () {})],
    ["AsyncGenerator.prototype", () => getProto(async function* () {}).prototype],
    ["TypedArray", () => getProto(Uint8Array)],
    ["TypedArray.prototype", () => getProto(Uint8Array.prototype)],
    ["ArrayIterator.prototype", () => getProto([][Symbol.iterator]())],
    ["Iterator.prototype", () => getProto(getProto([][Symbol.iterator]()))],
    ["StringIterator.prototype", () => getProto(""[Symbol.iterator]())],
    ["MapIterator.prototype", () => getProto(new Map()[Symbol.iterator]())],
    ["SetIterator.prototype", () => getProto(new Set()[Symbol.iterator]())],
    ["RegExpStringIterator.prototype", () => getProto(/x/g[Symbol.matchAll](""))],
  ];
  for (const [label, get] of intrinsics) {
    try {
      add(label, get());
    } catch { /* not in this engine */ }
  }
  return out;
}

interface Guarded {
  label: string;
  obj: object;
  proto: object | null;
  extensible: boolean;
  keys: PropertyKey[];
  descs: PropertyDescriptor[];
}

type Snapshot = Guarded[];

function snapshotGlobals(): Snapshot {
  const out: Snapshot = [];
  for (const [label, obj] of guardedObjects()) {
    const keys = ownKeys(obj);
    const descs: PropertyDescriptor[] = [];
    for (let i = 0; i < keys.length; i++) descs[i] = getOwnDesc(obj, keys[i])!;
    out[out.length] = { label, obj, proto: getProto(obj), extensible: isExtensible(obj), keys, descs };
  }
  return out;
}

function sameDescriptor(a: PropertyDescriptor, b: PropertyDescriptor): boolean {
  return sameValue(a.value, b.value) && a.get === b.get && a.set === b.set;
}

/** Puts back what changed since `snap`, and names it. Calls only the captured intrinsics. */
function restoreGlobals(snap: Snapshot): string[] {
  const changed: string[] = [];
  const note = (what: string) => {
    changed[changed.length] = what;
  };
  for (let n = 0; n < snap.length; n++) {
    const { label, obj, proto, extensible, keys, descs } = snap[n];
    if (getProto(obj) !== proto) {
      note(label + ".[[Prototype]]");
      try {
        setProto(obj, proto);
      } catch { /* reported */ }
    }
    if (extensible && !isExtensible(obj)) note(label + " (made non-extensible)");
    const now = ownKeys(obj);
    for (let i = 0; i < now.length; i++) {
      const key = now[i];
      const d = getOwnDesc(obj, key);
      let at = -1;
      for (let j = 0; j < keys.length; j++) {
        if (keys[j] === key) {
          at = j;
          break;
        }
      }
      if (at >= 0 && d && sameDescriptor(descs[at], d)) continue;
      note(label + "." + keyText(key));
      try {
        if (at >= 0) defineProp(obj, key, descs[at]);
        else delete (obj as Record<PropertyKey, unknown>)[key];
      } catch { /* non-configurable: reported, nothing more to do */ }
    }
    for (let j = 0; j < keys.length; j++) {
      if (hasOwn(obj, keys[j])) continue;
      note(label + "." + keyText(keys[j]));
      try {
        defineProp(obj, keys[j], descs[j]);
      } catch { /* reported */ }
    }
  }
  return changed;
}

/**
 * While the dry run's modules run, the realm's code-from-text entry points throw: the Function
 * constructors (reachable from any function's `.constructor`) and eval would otherwise compile
 * sloppy code whose `this` is the real global object, past the fake one the modules are given.
 * Returns the function that puts them back.
 */
function lockCompilers(): () => void {
  const saved: [object, PropertyKey, PropertyDescriptor][] = [];
  const refuse = (name: string, prototype: unknown) => {
    const f = function () {
      throw new TypeError(`${name} is not available while a plugin is checked`);
    };
    try {
      defineProp(f, "name", { value: name });
      defineProp(f, "prototype", { value: prototype });
    } catch { /* cosmetic */ }
    return f;
  };
  const swap = (obj: object | null | undefined, key: PropertyKey, value: unknown) => {
    if (!obj) return;
    const d = getOwnDesc(obj, key);
    if (!d || (!d.configurable && !d.writable)) return;
    saved[saved.length] = [obj, key, d];
    try {
      defineProp(obj, key, { value, writable: true, configurable: true, enumerable: d.enumerable });
    } catch { /* left as it was */ }
  };
  const kinds: [string, object | null][] = [
    ["Function", RealFunction.prototype],
    ["GeneratorFunction", getProto(function* () {})],
    ["AsyncFunction", getProto(async function () {})],
    ["AsyncGeneratorFunction", getProto(async function* () {})],
  ];
  for (const [name, prototype] of kinds) swap(prototype, "constructor", refuse(name, prototype));
  swap(globalThis, "Function", refuse("Function", RealFunction.prototype));
  swap(globalThis, "eval", refuse("eval", undefined));
  return () => {
    for (let i = saved.length - 1; i >= 0; i--) {
      const [obj, key, d] = saved[i];
      try {
        defineProp(obj, key, d);
      } catch { /* the guard reports it */ }
    }
  };
}

/** The shared global object as the dry run's modules see it (see dryRunInner). */
function sandboxGlobal(writes: string[], own: Ns): object {
  const target: Ns = {};
  const record = (key: PropertyKey) => {
    if (writes.length < 20) writes.push(`globalThis.${String(key)}`);
  };
  const view: object = new Proxy(target, {
    get(t, key) {
      if (key in t) return t[key as string];
      if (key === "globalThis" || ((key === "window" || key === "self") && key in globalThis)) return view;
      if (typeof key === "string" && key in own) return own[key];
      return Reflect.get(globalThis, key);
    },
    has: (t, key) => key in t || (typeof key === "string" && key in own && own[key] !== undefined) || (key !== "phoenix" && key in globalThis),
    set(t, key, value) {
      record(key);
      t[key as string] = value;
      return true;
    },
    defineProperty(t, key, d) {
      record(key);
      return Reflect.defineProperty(t, key, d);
    },
    deleteProperty(t, key) {
      record(key);
      return Reflect.deleteProperty(t, key);
    },
  });
  return view;
}

// The build realm outlives the dry run, and a garbage collection set off by another plugin
// between build steps would queue a FinalizationRegistry callback that then runs outside every
// step deadline (in pu's next job drain, which has none). The modules get look-alikes that
// never call back; WeakRef holds strongly, which is the same thing for a realm about to go.
class InertFinalizationRegistry {
  constructor(cleanup: unknown) {
    if (typeof cleanup !== "function") throw new TypeError("FinalizationRegistry: cleanup must be callable");
  }
  register(_target: unknown, _held?: unknown, _token?: unknown): void {}
  unregister(_token: unknown): boolean {
    return false;
  }
}

class InertWeakRef<T extends object> {
  private readonly target: T;
  constructor(target: T) {
    if ((typeof target !== "object" && typeof target !== "function") || target === null) {
      throw new TypeError("WeakRef: target must be an object");
    }
    this.target = target;
  }
  deref(): T {
    return this.target;
  }
}

const INERT_GLOBALS: [string, unknown][] = [
  ["FinalizationRegistry", InertFinalizationRegistry],
  ["WeakRef", InertWeakRef],
];

/** A failure inside a module, carried up the require chain with its depth. */
class LinkError extends Error {
  depth = 0;
  constructor(public path: string, public text: string) {
    super(`${path}: ${text}`);
  }
}

/**
 * Links and evaluates the graph from its entry, CommonJS style (cycles see partial exports),
 * then lets the work it deferred run (promise jobs, zero-delay timers; `pause` is the host's
 * turn, when it has one) before checking the shared globals, so a deferred write is caught too.
 */
export async function dryRun(g: Graph, o: DryRunOptions): Promise<DryRun> {
  const snap = snapshotGlobals();
  let closed = false;
  const writes: string[] = [];
  const unlock = lockCompilers();
  let result: DryRun;
  try {
    result = dryRunInner(g, o, () => closed, writes);
    for (let i = 0; i < (o.pause ? 2 : 50); i++) await (o.pause ? o.pause() : Promise.resolve());
  } finally {
    closed = true;
    unlock();
  }
  const restored = restoreGlobals(snap);
  const changed: string[] = [];
  for (let i = 0; i < writes.length; i++) changed[changed.length] = writes[i];
  for (let i = 0; i < restored.length; i++) changed[changed.length] = restored[i];
  if (changed.length && result.ok) {
    return {
      ok: false,
      code: "link",
      detail: `changes shared globals: ${changed.slice(0, 8).join(", ")}`,
      ms: result.ms,
    };
  }
  return result;
}

function dryRunInner(g: Graph, o: DryRunOptions, closed: () => boolean, writes: string[]): DryRun {
  const t0 = Date.now();
  const cap: Captured = { defs: [], blocked: 0, migrations: [] };
  const timers = sandboxTimers(o.log, closed);
  const shims = sandboxRegistry(cap, o.log, timers.sleep);
  const empty = asModule({});
  const reactDefault = (shims["react.ts"] as Ns).default;
  const sandboxLocals: Ns = {
    ...locals,
    fetch: o.fetch ?? blockedFetch,
    setTimeout: timers.setTimeout,
    clearTimeout: timers.clearTimeout,
    setInterval: timers.setInterval,
    clearInterval: timers.clearInterval,
  };
  // The shim's window, document, storage and location reach the real phoenix (storage writes,
  // link opening, copying). The dry run hands out inert copies: memory storage, no-op links and
  // a window whose timers and fetch are the sandboxed ones and whose writes stay local.
  const memStore = () => {
    const m = new Map<string, string>();
    return {
      getItem: (k: string) => m.get(String(k)) ?? null,
      setItem: (k: string, v: unknown) => void m.set(String(k), String(v)),
      removeItem: (k: string) => void m.delete(String(k)),
      clear: () => m.clear(),
      key: (i: number) => [...m.keys()][i] ?? null,
      get length() {
        return m.size;
      },
    };
  };
  const inertLocation = { ...(locals.location as Ns), assign() {}, replace() {}, reload() {} };
  const inertNavigator = {
    ...(locals.navigator as Ns),
    clipboard: { writeText: async () => {}, readText: async () => "", write: async () => {} },
  };
  const windowOver: Ns = {
    fetch: sandboxLocals.fetch,
    setTimeout: timers.setTimeout,
    clearTimeout: timers.clearTimeout,
    setInterval: timers.setInterval,
    clearInterval: timers.clearInterval,
    localStorage: memStore(),
    sessionStorage: memStore(),
    location: inertLocation,
    navigator: inertNavigator,
    open: () => null,
  };
  const realWindow = locals.window as Ns;
  const selfNames = new Set<PropertyKey>(["window", "self", "top", "parent", "globalThis"]);
  // Stays covered after `delete window.fetch`: the read must not fall through to the real one.
  const guarded = new Set<PropertyKey>(Object.keys(windowOver));
  const covered = (k: PropertyKey) => guarded.has(k) || (typeof k === "string" && k in windowOver);
  const sandWindow: Ns = new Proxy(realWindow, {
    get: (t, k) => {
      if (selfNames.has(k)) return sandWindow;
      if (covered(k)) return windowOver[k as string];
      return Reflect.get(t, k);
    },
    // Descriptors too: without this trap Object.getOwnPropertyDescriptor(window, "fetch")
    // reaches the real window's own fetch, which calls the builder host's unchecked fetch.
    getOwnPropertyDescriptor: (t, k) => {
      const real = Reflect.getOwnPropertyDescriptor(t, k);
      const over = selfNames.has(k) || covered(k);
      if (!over) return real;
      const value = selfNames.has(k) ? sandWindow : windowOver[k as string];
      // A proxy may neither hide a non-configurable property nor report it changed: such a
      // one (none of the shim's are) cannot be read this way in the dry run at all.
      if (real && real.configurable === false) throw new TypeError(`window.${String(k)} is not readable in the dry run`);
      if (!real && !Object.isExtensible(t)) return undefined;
      // Deleted in the dry run: gone, as on a real window.
      if (!selfNames.has(k) && !(k in windowOver)) {
        if (real && !Object.isExtensible(t)) throw new TypeError(`window.${String(k)} is not readable in the dry run`);
        return undefined;
      }
      return { value, writable: true, enumerable: real?.enumerable ?? true, configurable: true };
    },
    set: (_t, k, v) => {
      if (typeof k === "string") windowOver[k] = v;
      return true;
    },
    defineProperty: (_t, k, d) => {
      if (typeof k === "string") windowOver[k] = d.value;
      return true;
    },
    deleteProperty: (_t, k) => {
      if (typeof k === "string") delete windowOver[k];
      return true;
    },
  });
  Object.assign(sandboxLocals, {
    window: sandWindow,
    self: sandWindow,
    localStorage: windowOver.localStorage,
    sessionStorage: windowOver.sessionStorage,
    location: inertLocation,
    navigator: inertNavigator,
  });
  const native = makeVencordNative(() => stubCjs);
  const values = MODULE_PARAMS.slice(4).map((p) =>
    p in DEFINE_LITERALS
      ? DEFINE_LITERALS[p]
      : DEFINE_STUBS.includes(p)
        ? stubCjs
        : p === NATIVE_PARAM
          ? native
          : sandboxLocals[p],
  );
  // pu's real `phoenix` may be on the global object (older builds' Console page put it there),
  // and globalThis.fetch is real in a realm with bundled plugins: modules see neither. They
  // get no `phoenix`, and a global object that reads through to the built-ins but hands out
  // the sandboxed locals and records every write (a write fails the build, see dryRun).
  const inert: Ns = {};
  for (const [name, value] of INERT_GLOBALS) if (name in globalThis) inert[name] = value;
  const fakeGlobal = sandboxGlobal(writes, { ...sandboxLocals, ...inert, phoenix: undefined });
  // window and self only where the real realm has them, so typeof checks match the real run.
  // Where it has not, they are not declared at all: a plain read of `window` must throw a
  // ReferenceError here exactly as it will when the plugin loads on the phone.
  const shadowNames: string[] = [];
  const shadowed: unknown[] = [];
  for (const [name, value] of [["phoenix", undefined], ["globalThis", fakeGlobal], ["window", fakeGlobal], ["self", fakeGlobal]] as const) {
    if ((name === "window" || name === "self") && !(name in globalThis)) continue;
    // Already a module parameter (the shim's window/self are locals): no second declaration.
    if (MODULE_PARAMS.includes(name)) continue;
    shadowNames.push(name);
    shadowed.push(value);
  }
  for (const name of Object.keys(inert)) {
    if (MODULE_PARAMS.includes(name) || shadowNames.includes(name)) continue;
    shadowNames.push(name);
    shadowed.push(inert[name]);
  }
  const modules = new Map<string, { exports: unknown }>();

  const requireFrom = (from: string) => (spec: string): unknown => {
    const r = g.files.get(from)?.links[spec];
    if (!r) return stubCjs;
    switch (r.kind) {
      case "file":
        return evaluate(r.path);
      case "shim":
        return shims[r.key] ?? stubCjs;
      case "empty":
        return empty;
      default:
        return stubCjs;
    }
  };

  const evaluate = (path: string): unknown => {
    const done = modules.get(path);
    if (done) return done.exports;
    const rec = g.files.get(path);
    if (!rec) throw new LinkError(path, "not fetched");
    const module = { exports: {} as unknown };
    modules.set(path, module);
    let fn: Function;
    try {
      // Same shape as the emitted plugin (emit.ts moduleFunction): strict code, these
      // parameters, the body in an inner function so its declarations may shadow them.
      fn = new RealFunction(...MODULE_PARAMS, ...shadowNames, `"use strict";${wrapBody(rec.js)}`);
    } catch (e) {
      throw new LinkError(path, `compile: ${errText(e, 240)}`);
    }
    try {
      fn(requireFrom(path), module, module.exports, reactDefault, ...values, ...shadowed);
    } catch (e) {
      // Keep the innermost failure: the module that actually threw, and what it threw.
      if (e instanceof LinkError) {
        e.depth++;
        throw e;
      }
      throw new LinkError(path, errText(e, 240));
    }
    finishStarExports(modules.values() as Iterable<{ exports: unknown; __stars?: (() => void)[] }>);
    return module.exports;
  };

  let entryExports: unknown;
  try {
    entryExports = evaluate(g.entry);
  } catch (e) {
    const detail =
      e instanceof LinkError
        ? `${e.path}: ${e.text}${e.depth ? ` (imported from ${g.entry}, ${e.depth} level${e.depth > 1 ? "s" : ""} down)` : ""}`
        : errText(e, 300);
    return { ok: false, code: "link", detail, ms: Date.now() - t0 };
  }
  const def = pickDefinition(cap.defs, entryExports);
  if (!def || typeof def.name !== "string" || !def.name) {
    return { ok: false, code: "no-plugin", detail: "module graph ran but definePlugin was never called", ms: Date.now() - t0 };
  }
  return { ok: true, def, name: def.name, blocked: cap.blocked, ms: Date.now() - t0, formerly: formerNames(cap, def.name) };
}
