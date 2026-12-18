// SPDX-License-Identifier: GPL-3.0-or-later
// Core of the translator: turns an Equicord-style `definePlugin({...})` into live
// registrations on pu's global `phoenix` object. The bundled plugin file runs top-level,
// so definePlugin() has the side effect of starting the plugin immediately.

import { registerCommand } from "./commands";
import { FluxDispatcher, type FluxCallback } from "./flux";
import { addClickListener, addPreSendListener, addPreEditListener, type MessageObject } from "./messageEvents";
import { bindPluginSettings } from "./settings";
import { addContextMenuPatch, removeContextMenuPatch, setMenuOwner, type NavContextMenuPatchCallback } from "./menu";
import {
  addChatBarButton,
  addChannelToolbarButton,
  addHeaderBarButton,
  addMemberListDecorator,
  addMessageAccessory,
  addMessageDecoration,
  addMessagePopoverButton,
  addProfileSection,
  addUserAreaButton,
  removeAllUi,
  setUiOwner,
} from "./ui";
import { addProfileBadge, removeProfileBadge, type ProfileBadge } from "./badges";

export interface PluginAuthor {
  name: string;
  id?: bigint | string;
}

export interface PluginDef {
  name: string;
  description: string;
  authors: PluginAuthor[];
  // Equicord lifecycle. We ignore `patches` (web-only); a plugin that relies on them
  // should have had them rewritten for Phoenix before bundling.
  start?(): void | Promise<void>;
  stop?(): void | Promise<void>;
  settings?: unknown;
  // Everything else Equicord allows is accepted and ignored so plugin source compiles.
  [key: string]: unknown;
}

// Unload handlers the shim and the plugin register; run when the plugin is disabled/reloaded.
const cleanups: Array<() => void> = [];
export function onCleanup(fn: () => void): void {
  cleanups.push(fn);
}
export function offCleanup(fn: () => void): void {
  const at = cleanups.indexOf(fn);
  if (at >= 0) cleanups.splice(at, 1);
}

let started = false;
let startedName = "";

/** The name of the plugin this bundle started, once definePlugin ran. */
export function runningPluginName(): string {
  return startedName;
}

export function definePlugin(def: PluginDef): PluginDef {
  // Phoenix loads one plugin per JS file, so there is exactly one definePlugin per bundle.
  if (started) {
    phoenix.log.warn(`[${def.name}] definePlugin called twice in one bundle; ignoring the second`);
    return def;
  }
  started = true;
  startedName = typeof def.name === "string" ? def.name : "";

  // Tells pu the plugin failed to start (phoenix.fail, when this pu has it): the plugin page
  // shows the error, and the Equicord installer rolls a fresh install back instead of
  // reporting it running.
  const failed = (what: string, e: unknown) => {
    const text = `${what}: ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`;
    phoenix.log.error(`[${def.name}] ${text}`);
    const fail = (phoenix as unknown as { fail?: (message: string) => void }).fail;
    if (typeof fail === "function") {
      try {
        fail(text);
      } catch { /* reporting is best-effort */ }
    }
  };

  try {
    bindPluginSettings(def.settings, def.name);
  } catch (e) {
    phoenix.log.error(`[${def.name}] settings failed:`, String(e));
  }

  // Equicord's order (PluginManager.startPlugin): start() first; if it throws, the plugin is
  // not started and none of its commands, send/edit hooks or flux handlers are wired, so a
  // failed plugin never keeps working behind a "failed" page (cold start, re-enable).
  let running = false;
  const shutDown = () => {
    for (const fn of cleanups.splice(0)) {
      try {
        fn();
      } catch (e) {
        phoenix.log.error(`[${def.name}] cleanup failed:`, String(e));
      }
    }
    if (!running) return;
    running = false;
    try {
      void def.stop?.();
    } catch (e) {
      phoenix.log.error(`[${def.name}] stop() failed:`, String(e));
    }
  };
  phoenix.onUnload(shutDown);

  try {
    const r = def.start?.();
    // Equicord's PluginManager doesn't await start(): a rejected promise is only logged and the
    // plugin stays on. Many reject only because a fetch failed (offline, a badge server down),
    // so it is not treated as a crash that turns the plugin off.
    if (r instanceof Promise) {
      r.catch((e) => {
        phoenix.log.error(`[${def.name}] start() rejected:`, e instanceof Error ? `${e.name}: ${e.message}` : String(e));
      });
    }
  } catch (e) {
    // What start() wired before it threw (a send listener, a command) comes off now; stop()
    // is not run, as in Equicord, since the plugin never started.
    failed("start() failed", e);
    shutDown();
    return def;
  }
  running = true;
  blockAnalytics(def);

  // Equicord plugins that declare slash commands list them on the def; register each.
  // Static import; the runtime<->commands cycle is safe because both bindings are used only
  // at call time, and esbuild bundles everything into one file (no runtime module loader).
  const cmds = (def as { commands?: unknown }).commands;
  if (Array.isArray(cmds)) {
    for (const c of cmds) {
      try {
        registerCommand(c, def.name);
      } catch (e) {
        phoenix.log.error(`[${def.name}] command register failed:`, String(e));
      }
    }
  }

  // Equicord's MessageEventsAPI auto-wires these def methods; we do the same so plugins that
  // declare them (ClearURLs, etc.) run unchanged. `this` must stay bound to def.
  const obms = (def as { onBeforeMessageSend?: Function }).onBeforeMessageSend;
  if (typeof obms === "function") {
    addPreSendListener((cid: string, msg: MessageObject) => obms.call(def, cid, msg));
  }
  const obme = (def as { onBeforeMessageEdit?: Function }).onBeforeMessageEdit;
  if (typeof obme === "function") {
    addPreEditListener((cid: string, mid: string, msg: MessageObject) => obme.call(def, cid, mid, msg));
  }
  const omc = (def as { onMessageClick?: Function }).onMessageClick;
  if (typeof omc === "function") {
    addClickListener((message: unknown, channel: unknown, event: unknown) => omc.call(def, message, channel, event));
  }

  wireUi(def);

  // Equicord's PluginManager subscribes every `flux: { EVENT: handler }` entry with `this` bound
  // to the plugin, logs a handler's throw or rejection, and unsubscribes on stop. Many plugins
  // (notifiers, loggers) do all their work there.
  subscribeFlux(def);
  return def;
}

// NoTrack's webpack patches, as request blocks: the AnalyticsTrackingStore patches stop POST
// /science (all of it, or all but the events isBadgeEvent keeps) and the METRICS_V2 one stops
// POST /metrics/v2. Each patch's predicate is checked per request, so a settings change applies
// without a restart. Answering 204 instead of dropping keeps the client from queueing a retry.
interface WebPatch {
  find?: unknown;
  predicate?: () => boolean;
}
function blockAnalytics(def: PluginDef) {
  const patches = Array.isArray(def.patches) ? (def.patches as WebPatch[]) : [];
  const live = (find: string) => {
    const patch = patches.find((p) => p && p.find === find);
    if (!patch) return undefined;
    return () => {
      try {
        return typeof patch.predicate !== "function" || patch.predicate.call(def) !== false;
      } catch {
        return false;
      }
    };
  };
  const all = live("AnalyticsActionHandlers.handle");
  const badges = live('"AnalyticsTrackingStore"');
  const metrics = live(".METRICS_V2");
  if (!all && !badges && !metrics) return;
  const onRequest = (phoenix.discord as { onRequest?: Phoenix.Discord["onRequest"] } | undefined)?.onRequest;
  if (typeof onRequest !== "function") {
    phoenix.log.warn(`[${def.name}] analytics stay on: this plugin needs discord-write`);
    return;
  }
  const done = { response: { status: 204 } };
  if (all || badges) {
    const isBadgeEvent = def.isBadgeEvent as ((type: unknown, properties: unknown) => boolean) | undefined;
    const remove = onRequest({ method: "POST", pathPrefix: "/science" }, (req) => {
      if (all?.()) return done;
      if (!badges?.()) return undefined;
      const body = req.json<{ events?: Array<{ type?: unknown; properties?: unknown }> }>();
      if (!body || !Array.isArray(body.events) || typeof isBadgeEvent !== "function") return done;
      const events = body.events.filter((e) => {
        try {
          return !!e && isBadgeEvent.call(def, e.type, e.properties);
        } catch {
          return false;
        }
      });
      if (!events.length) return done;
      return events.length === body.events.length ? undefined : { body: { ...body, events } };
    });
    onCleanup(remove);
  }
  if (metrics) {
    const remove = onRequest({ method: "POST", pathPrefix: "/metrics/v2" }, () => (metrics() ? done : undefined));
    onCleanup(remove);
  }
}

// The UI parts of a definition, as Equicord's PluginManager.startPlugin adds them.
function wireUi(def: PluginDef) {
  const name = def.name;
  setMenuOwner(name);
  setUiOwner(name);
  onCleanup(removeAllUi);
  const step = (what: string, fn: () => void) => {
    try {
      fn();
    } catch (e) {
      phoenix.log.error(`[${name}] ${what} failed:`, e instanceof Error ? `${e.name}: ${e.message}` : String(e));
    }
  };
  const bound = <T>(f: T): T => (typeof f === "function" ? (f as Function).bind(def) : f);
  const menus = def.contextMenus as Record<string, NavContextMenuPatchCallback> | undefined;
  if (menus && typeof menus === "object") {
    for (const [navId, patch] of Object.entries(menus)) {
      if (typeof patch !== "function") continue;
      step(`context menu ${navId}`, () => {
        addContextMenuPatch(navId, patch);
        onCleanup(() => removeContextMenuPatch(navId, patch));
      });
    }
  }
  const popover = def.messagePopoverButton as { render?: unknown; icon?: unknown } | undefined;
  if (popover && typeof popover.render === "function") {
    step("message button", () => addMessagePopoverButton(name, bound(popover.render) as never, popover.icon));
  }
  const chat = def.chatBarButton as { render?: unknown; icon?: unknown } | undefined;
  if (chat && typeof chat.render === "function") {
    step("chat bar button", () => addChatBarButton(name, bound(chat.render) as never, chat.icon));
  }
  if (typeof def.renderMessageAccessory === "function") {
    step("message accessory", () => addMessageAccessory(name, bound(def.renderMessageAccessory) as never));
  }
  if (typeof def.renderMessageDecoration === "function") {
    step("message decoration", () => addMessageDecoration(name, bound(def.renderMessageDecoration) as never));
  }
  if (typeof def.renderMemberListDecorator === "function") {
    step("member list decoration", () => addMemberListDecorator(name, bound(def.renderMemberListDecorator) as never));
  }
  const header = def.headerBarButton as { render?: unknown; priority?: number; location?: string } | undefined;
  if (header && typeof header.render === "function") {
    const add = header.location === "channeltoolbar" ? addChannelToolbarButton : addHeaderBarButton;
    step("header button", () => add(name, bound(header.render) as never, header.priority ?? 0));
  }
  const userArea = def.userAreaButton as { render?: unknown; priority?: number; icon?: unknown } | undefined;
  if (userArea && typeof userArea.render === "function") {
    step("account button", () => addUserAreaButton(name, bound(userArea.render) as never, userArea.priority ?? 0, userArea.icon));
  }
  const badges = def.userProfileBadges ?? (def.userProfileBadge ? [def.userProfileBadge] : undefined);
  if (Array.isArray(badges)) {
    for (const b of badges as ProfileBadge[]) {
      step("profile badge", () => {
        addProfileBadge(b);
        onCleanup(() => removeProfileBadge(b));
      });
    }
  }
  const section = def.renderProfileSection as { render?: unknown; priority?: number } | undefined;
  if (section && typeof section.render === "function") {
    step("profile section", () => addProfileSection(name, bound(section.render) as never, section.priority ?? 0));
  }
  if (def.renderNicknameIcon || def.renderProfileCollection || def.audioProcessor || def.chatBarButtonWrapper) {
    phoenix.log.warn(`[${name}] some of this plugin's UI has no Phoenix equivalent and is left out`);
  }
}

function subscribeFlux(def: PluginDef) {
  const flux = def.flux;
  if (!flux || typeof flux !== "object") return;
  const report = (event: string, e: unknown) =>
    phoenix.log.error(`[${def.name}] flux handler for ${event} failed:`, e instanceof Error ? `${e.name}: ${e.message}` : String(e));
  for (const [event, handler] of Object.entries(flux as Record<string, unknown>)) {
    if (typeof handler !== "function") continue;
    const wrapped: FluxCallback = function (this: unknown, ...args: unknown[]) {
      try {
        const r = (handler as Function).apply(def, args);
        if (r && typeof (r as Promise<unknown>).then === "function") {
          (r as Promise<unknown>).then(undefined, (e) => report(event, e));
        }
      } catch (e) {
        report(event, e);
      }
    } as FluxCallback;
    try {
      FluxDispatcher.subscribe(event, wrapped);
      onCleanup(() => FluxDispatcher.unsubscribe(event, wrapped));
    } catch (e) {
      report(event, e);
    }
  }
}

// Equicord plugins often read `Devs` for author entries; we don't ship the roster, so any
// author reference resolves to a name-only stub via a Proxy.
export const Devs: Record<string, PluginAuthor> = new Proxy({}, {
  get: (_t, key) => ({ name: String(key), id: 0n }),
});
export const EquicordDevs = Devs;

export const enum OptionType {
  STRING,
  NUMBER,
  BIGINT,
  BOOLEAN,
  SELECT,
  SLIDER,
  COMPONENT,
  CUSTOM,
}
