// SPDX-License-Identifier: GPL-3.0-or-later
// FluxDispatcher -> phoenix gateway hooks.
// Equicord keys actions by SCREAMING_SNAKE ("MESSAGE_CREATE"); phoenix.gateway keys by
// camelCase ("messageCreate"). We translate, subscribe through phoenix.on (fires after the
// client handled the event, like a Flux store would), and keep a local listener set so
// plugin-driven dispatch() still reaches plugin subscribers.

import { pressRowAction } from "./state";

export type FluxAction = { type: string; [k: string]: unknown };
export type FluxCallback = (action: FluxAction) => void;

const subscribers = new Map<string, Set<FluxCallback>>();
const wired = new Set<string>();

export function actionToGatewayKey(type: string): string {
  // MESSAGE_CREATE -> messageCreate
  return type
    .toLowerCase()
    .split("_")
    .map((p, i) => (i === 0 ? p : p.charAt(0).toUpperCase() + p.slice(1)))
    .join("");
}

// Web client Flux actions that are no gateway event of their own, with the gateway event
// Phoenix fires at the same moment. CONNECTION_OPEN is the client's "session is up" action,
// sent once the gateway's READY arrived. Only subscribers use these: dispatch() never feeds a
// stand-in event to the client's own handler, since a made-up READY would reset its session.
export const STAND_INS: Readonly<Record<string, string>> = Object.freeze({
  CONNECTION_OPEN: "READY",
  // The client batches voice state changes into one action with a list; Phoenix sees each.
  VOICE_STATE_UPDATES: "VOICE_STATE_UPDATE",
});

// The voice channel each user was last seen in, for VOICE_STATE_UPDATES' oldChannelId.
const lastVoiceChannel = new Map<string, string | null>();
// Where a user not seen in an update yet is (VoiceStateStore, filled from joined guilds).
let voiceSource: ((userId: string) => string | null) | undefined;

export function setVoiceSource(source: (userId: string) => string | null) {
  voiceSource = source;
}

/** Notes where `userId` was before an update the stores take first, unless already known. */
export function seedVoiceChannel(userId: string, channelId: string | null) {
  if (userId && !lastVoiceChannel.has(userId)) lastVoiceChannel.set(userId, channelId);
}

function voiceState(p: Raw): Raw {
  const userId = String(p.user_id ?? "");
  const oldChannelId = (lastVoiceChannel.has(userId) ? lastVoiceChannel.get(userId) : voiceSource?.(userId)) ?? null;
  const channelId = (p.channel_id ?? null) as string | null;
  if (userId) lastVoiceChannel.set(userId, channelId);
  const member = (p.member && typeof p.member === "object" ? p.member : undefined) as Raw | undefined;
  return {
    userId,
    channelId,
    oldChannelId,
    guildId: p.guild_id ?? null,
    sessionId: p.session_id,
    mute: p.mute === true,
    deaf: p.deaf === true,
    selfMute: p.self_mute === true,
    selfDeaf: p.self_deaf === true,
    selfVideo: p.self_video === true,
    selfStream: p.self_stream === true,
    suppress: p.suppress === true,
    requestToSpeakTimestamp: p.request_to_speak_timestamp ?? null,
    user: member?.user,
    member,
  };
}

/** The gateway handle and its key that a subscriber to `type` listens on, if this build has one. */
export function gatewayFor(type: string): { key: string; sig: unknown } | null {
  const gateway = phoenix.gateway as Record<string, unknown>;
  const key = actionToGatewayKey(type);
  if (gateway[key]) return { key, sig: gateway[key] };
  const standIn = STAND_INS[type];
  if (!standIn) return null;
  const standInKey = actionToGatewayKey(standIn);
  return gateway[standInKey] ? { key: standInKey, sig: gateway[standInKey] } : null;
}

function wire(type: string) {
  if (wired.has(type)) return;
  wired.add(type);
  const found = gatewayFor(type);
  if (!found) {
    // No gateway at all: the build gave this plugin no `gateway` permission (nothing it uses
    // listens to events), so there is nothing to warn about.
    if (Object.keys(phoenix.gateway as object).length) {
      phoenix.log.warn(`[Flux] gateway event ${type} (${actionToGatewayKey(type)}) not found on this build`);
    }
    return;
  }
  phoenix.on(found.sig as never, (payload: unknown) => emitLocal(toAction(type, payload)));
}

type Raw = Record<string, unknown>;

// The payload's own numeric `type` (channel type, reaction type), which the action's event-name
// `type` overwrites. Kept under a symbol so it survives spreads and toRaw can put it back.
const RAW_TYPE = Symbol("rawType");

/** The payload's own numeric `type` an action kept (a relationship's, a channel's), if any. */
export function rawType(action: FluxAction): unknown {
  return (action as Raw & { [RAW_TYPE]?: unknown })[RAW_TYPE];
}

// pu hands over the raw gateway payload; Equicord handlers expect the client's Flux action.
// Messages, channels, threads and interactions carry their own numeric `type`, so the event
// name always goes last and the message events are wrapped the way Discord's client does.
export function toAction(type: string, payload: unknown): FluxAction {
  const p = (payload && typeof payload === "object" ? payload : {}) as Raw;
  switch (type) {
    case "MESSAGE_CREATE":
      return {
        type,
        channelId: p.channel_id,
        guildId: p.guild_id,
        message: p,
        optimistic: false,
        isPushNotification: false,
      };
    case "MESSAGE_UPDATE":
      return { type, guildId: p.guild_id, message: p };
    case "MESSAGE_DELETE":
      return { type, id: p.id, channelId: p.channel_id, guildId: p.guild_id };
    case "MESSAGE_DELETE_BULK":
      return { type, ids: p.ids, channelId: p.channel_id, guildId: p.guild_id };
    case "VOICE_STATE_UPDATES":
      return { type, voiceStates: [voiceState(p)] };
    case "CONNECTION_OPEN":
      // From READY: the client's action carries the same user and guilds, camelCased.
      return { ...p, type, sessionId: p.session_id, analyticsToken: p.analytics_token };
    default: {
      const action: FluxAction = { ...p, type };
      if ("type" in p) (action as Raw & { [RAW_TYPE]?: unknown })[RAW_TYPE] = p.type;
      return action;
    }
  }
}

// The inverse of toAction: what pu's gateway handler expects as event data. Plugins dispatch the
// client's action shape (often with their own extra fields), which the native handler can't read.
export function toRaw(action: FluxAction): Raw {
  const a = action as Raw;
  const message = (a.message && typeof a.message === "object" ? a.message : {}) as Raw;
  switch (action.type) {
    case "MESSAGE_CREATE":
    case "MESSAGE_UPDATE":
      return {
        ...message,
        channel_id: message.channel_id ?? a.channelId,
        guild_id: message.guild_id ?? a.guildId,
      };
    case "MESSAGE_DELETE":
      return { id: a.id, channel_id: a.channelId, guild_id: a.guildId };
    case "MESSAGE_DELETE_BULK":
      return { ids: a.ids, channel_id: a.channelId, guild_id: a.guildId };
    case "VOICE_STATE_UPDATES": {
      const v = ((a.voiceStates as Raw[] | undefined) ?? [])[0] ?? {};
      return {
        user_id: v.userId,
        channel_id: v.channelId ?? null,
        guild_id: v.guildId ?? null,
        session_id: v.sessionId,
        mute: v.mute,
        deaf: v.deaf,
        self_mute: v.selfMute,
        self_deaf: v.selfDeaf,
        self_video: v.selfVideo,
        self_stream: v.selfStream,
        suppress: v.suppress,
      };
    }
    default: {
      const { type: _type, ...rest } = a;
      const kept = (a as Raw & { [RAW_TYPE]?: unknown })[RAW_TYPE];
      delete (rest as Raw & { [RAW_TYPE]?: unknown })[RAW_TYPE];
      if (kept !== undefined) rest.type = kept;
      return rest;
    }
  }
}

function emitLocal(action: FluxAction) {
  const set = subscribers.get(action.type);
  if (!set) return;
  for (const cb of [...set]) {
    try {
      cb(action);
    } catch (e) {
      phoenix.log.error(`[Flux] subscriber for ${action.type} failed:`, String(e));
    }
  }
}

let queueFullSaid = false;

type Interceptor = (action: FluxAction) => unknown;
const interceptors: Interceptor[] = [];

export const FluxDispatcher = {
  subscribe(type: string, cb: FluxCallback) {
    let set = subscribers.get(type);
    if (!set) subscribers.set(type, (set = new Set()));
    set.add(cb);
    wire(type);
  },
  unsubscribe(type: string, cb: FluxCallback) {
    subscribers.get(type)?.delete(cb);
  },
  dispatch(action: FluxAction) {
    // Notify local subscribers now, and try to feed the client's own handler.
    emitLocal(action);
    if (!action || typeof action.type !== "string") return Promise.resolve();
    // A message a plugin made up (createBotMessage) is shown with messages.addLocal/updateLocal,
    // which needs no gateway access and never reaches Discord.
    if (showLocal(action)) return Promise.resolve();
    // A reply started from a message click listener: the clicked row's own Reply.
    if (action.type === "CREATE_PENDING_REPLY" && pressRowAction("message.actions.reply")) return Promise.resolve();
    // Client-only actions (DELETE_PENDING_REPLY, ...) have no gateway event to feed.
    if (STAND_INS[action.type]) return Promise.resolve();
    const sig = (phoenix.gateway as Record<string, unknown>)[actionToGatewayKey(action.type)];
    if (sig) {
      try {
        phoenix.enqueue(sig as never, toRaw(action) as never);
      } catch (e) {
        // A full queue (a plugin dispatching in a loop) is said once; other refusals are
        // events the registry does not have.
        if (!queueFullSaid && /enqueue: the queue is full/.test(String(e))) {
          queueFullSaid = true;
          phoenix.log.warn("FluxDispatcher.dispatch:", String(e));
        }
      }
    }
    return Promise.resolve();
  },
  dispatchToLastSubscribed() {
    return Promise.resolve();
  },
  isDispatching() {
    return false;
  },
  wait(cb: () => void) {
    cb();
  },
  // Interceptors see the gateway events below before the client does, as the client's actions.
  // Returning true drops the event; changes to the action reach the client.
  _interceptors: interceptors,
  addInterceptor(fn: Interceptor) {
    if (typeof fn !== "function" || interceptors.includes(fn)) return;
    interceptors.push(fn);
    hookInterceptors();
  },
  removeInterceptor(fn: Interceptor) {
    const at = interceptors.indexOf(fn);
    if (at >= 0) interceptors.splice(at, 1);
  },
};

// The events interceptors may see. Each is a JS round trip per event, so the busy ones
// (presences, typing in large servers) are left out.
const INTERCEPTED = ["MESSAGE_CREATE", "MESSAGE_UPDATE", "MESSAGE_DELETE", "MESSAGE_REACTION_ADD", "VOICE_STATE_UPDATE", "CHANNEL_UPDATE"];
let interceptorsHooked = false;
function hookInterceptors() {
  if (interceptorsHooked) return;
  interceptorsHooked = true;
  const gateway = phoenix.gateway as Record<string, unknown>;
  const hook = (phoenix as unknown as { hook?: (sig: unknown, h: { before(p: unknown): unknown }) => void }).hook;
  if (typeof hook !== "function" || !Object.keys(gateway).length) {
    phoenix.log.warn("[Flux] interceptors need gateway access; this plugin's interceptor will not run");
    return;
  }
  for (const type of INTERCEPTED) {
    const sig = gateway[actionToGatewayKey(type)];
    if (!sig) continue;
    hook(sig, {
      before(payload: unknown) {
        if (!interceptors.length) return undefined;
        const action = toAction(type, payload);
        for (const fn of [...interceptors]) {
          try {
            if (fn(action) === true) return false;
          } catch (e) {
            phoenix.log.error("[Flux] interceptor failed:", String(e));
          }
        }
        // Message actions wrap the payload itself, so edits to action.message are already in it.
        if (type === "MESSAGE_CREATE" || type === "MESSAGE_UPDATE") return undefined;
        return toRaw(action);
      },
    });
  }
}

// Ids of messages made up by the plugin (createBotMessage), shown with messages.addLocal.
const localIds = new Map<string, string>();
export function markLocalMessage(id: string) {
  localIds.set(id, "");
}

function showLocal(action: FluxAction): boolean {
  if (action.type !== "MESSAGE_CREATE" && action.type !== "MESSAGE_UPDATE") return false;
  const m = action.message as Raw | undefined;
  if (!m || typeof m.id !== "string" || !localIds.has(m.id)) return false;
  const msgs = (phoenix as unknown as { messages?: Phoenix.Messages }).messages;
  if (!msgs) return true;
  const channelId = String(m.channel_id ?? action.channelId ?? "");
  try {
    const shown = localIds.get(m.id);
    if (action.type === "MESSAGE_CREATE" && !shown) {
      const author = (m.author ?? {}) as Raw;
      const name = String(author.global_name ?? author.globalName ?? author.username ?? "");
      const id = msgs.addLocal(channelId, String(m.content ?? ""), {
        ...(name ? { author: name } : {}),
        ...(Array.isArray(m.embeds) && m.embeds.length ? { embeds: m.embeds as never } : {}),
      });
      localIds.set(m.id, id);
    } else if (shown) {
      msgs.updateLocal({ ...(m as object), id: shown, channel_id: channelId } as never);
    }
  } catch (e) {
    phoenix.log.warn("[Flux] could not show a local message:", String(e));
  }
  return true;
}

export default FluxDispatcher;

// Minimal Flux.Store base for plugins that subclass it.
export class FluxStore {
  private cbs = new Set<() => void>();
  constructor(_dispatcher?: unknown, _actions?: Record<string, FluxCallback>) {}
  addChangeListener(cb: () => void) {
    this.cbs.add(cb);
  }
  removeChangeListener(cb: () => void) {
    this.cbs.delete(cb);
  }
  emitChange() {
    for (const cb of [...this.cbs]) cb();
  }
}

export const Flux = {
  Dispatcher: class {
    subscribe = FluxDispatcher.subscribe;
    unsubscribe = FluxDispatcher.unsubscribe;
    dispatch = FluxDispatcher.dispatch;
  },
  Store: FluxStore,
};
