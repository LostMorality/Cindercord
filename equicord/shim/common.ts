// SPDX-License-Identifier: GPL-3.0-or-later
// @webpack/common aggregator: the names Equicord plugins import most. Real implementations
// where Phoenix supports them; warn-stubs otherwise so a plugin loads and its supported parts
// run. A stub logs once when first touched so we can see what a given plugin actually needs.

export * from "./stores";
export { FluxDispatcher, Flux } from "./flux";
export { RestAPI, MessageActions, SnowflakeUtils } from "./rest";
export { Toasts, showToast } from "./toast";
export { React } from "./react";
export { zustandCreate, zustandPersist } from "./zustand";
import { React } from "./react";
import { warm } from "./stores";
import { openDiscordPath } from "./discordUtils";

// Stores fill from the current user and live messages; a plugin bundle with @webpack/common
// gets that once at load (warm() is idempotent).
void warm();

declare const require: (path: string) => unknown;
// The catch-all stub (_stub.js): what it hands back is safe to keep using (members are callable,
// calls give thenables, text is ""), so `moment.relativeTimeRounding(Math.floor)` or
// `moment(ts).format()` does nothing instead of throwing.
const unmapped = require("./_stub.js") as Record<string, object>;

const warned = new Set<string>();
function stub(name: string): unknown {
  const inner = unmapped[name] as (...a: unknown[]) => unknown;
  const warn = (text: string) => {
    if (warned.has(name)) return;
    warned.add(name);
    phoenix.log.warn(`[common] ${text}`);
  };
  return new Proxy(
    function () {} as unknown as object,
    {
      get(_t, prop: string | symbol) {
        // Not a thenable: an awaited or returned module value must stay itself.
        if (prop === "then") return undefined;
        if (typeof prop === "symbol") return Reflect.get(inner, prop);
        warn(`${name} is not available on Phoenix (plugin touched .${prop})`);
        return Reflect.get(inner, prop);
      },
      apply(_t, self, args) {
        warn(`${name}() is not available on Phoenix`);
        return Reflect.apply(inner, self, args);
      },
      construct(_t, args) {
        warn(`new ${name}() is not available on Phoenix`);
        return Reflect.construct(inner, args);
      },
    },
  );
}

// React hook re-exports (from the stub) so `import { useState } from "@webpack/common"` works.
export const { useState, useEffect, useRef, useMemo, useCallback, useLayoutEffect, useReducer } = React;

// Parser.parse: Discord renders markdown to React; plain text is what Phoenix can show, with
// timestamp markup (<t:1700000000:R>) written out the way Discord shows it.
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

function clock(d: Date, seconds: boolean): string {
  const h = d.getHours() % 12 || 12;
  const mm = String(d.getMinutes()).padStart(2, "0");
  const ss = seconds ? `:${String(d.getSeconds()).padStart(2, "0")}` : "";
  return `${h}:${mm}${ss} ${d.getHours() < 12 ? "AM" : "PM"}`;
}

function relative(ms: number): string {
  const s = Math.round(Math.abs(ms) / 1000);
  const steps: Array<[number, string]> = [[31536000, "year"], [2592000, "month"], [86400, "day"], [3600, "hour"], [60, "minute"]];
  let span = "a few seconds";
  if (s >= 45) {
    const [size, unit] = steps.find(([size]) => s >= size) ?? [60, "minute"];
    const n = Math.max(1, Math.round(s / size));
    span = n === 1 ? `${unit === "hour" ? "an" : "a"} ${unit}` : `${n} ${unit}s`;
  }
  return ms >= 0 ? `in ${span}` : `${span} ago`;
}

function timestampText(seconds: number, style = "f"): string {
  const d = new Date(seconds * 1000);
  if (Number.isNaN(d.getTime())) return "";
  const short = `${d.getMonth() + 1}/${d.getDate()}/${d.getFullYear()}`;
  const long = `${MONTHS[d.getMonth()]} ${d.getDate()}, ${d.getFullYear()}`;
  switch (style) {
    case "t": return clock(d, false);
    case "T": return clock(d, true);
    case "d": return short;
    case "D": return long;
    case "s": return `${short} ${clock(d, false)}`;
    case "S": return `${short} ${clock(d, true)}`;
    case "F": return `${DAYS[d.getDay()]}, ${long} ${clock(d, false)}`;
    case "R": return relative(d.getTime() - Date.now());
    default: return `${long} ${clock(d, false)}`;
  }
}

const plain = (text: unknown) =>
  typeof text === "string"
    ? text.replace(/<t:(-?\d{1,13})(?::([tTdDfFsSR]))?>/g, (whole, at: string, style?: string) => timestampText(Number(at), style) || whole)
    : "";

export const Parser = {
  parse: plain,
  parseTopic: plain,
  parseInlineReply: plain,
};

// Discord's route table, as far as plugins build URLs from it.
export const Constants = {
  Endpoints: new Proxy(
    {
      USER_PROFILE: (id: string) => `/users/${id}/profile`,
      USER: (id: string) => `/users/${id}`,
      MESSAGES: (channelId: string) => `/channels/${channelId}/messages`,
      MESSAGE: (channelId: string, id: string) => `/channels/${channelId}/messages/${id}`,
      CHANNEL: (id: string) => `/channels/${id}`,
      GUILD: (id: string) => `/guilds/${id}`,
      REACTIONS: (channelId: string, id: string, emoji: string) => `/channels/${channelId}/messages/${id}/reactions/${emoji}`,
      // Discord's link unfurler, as the web client calls it (not checked against a live build).
      UNFURL_EMBED_URLS: "/unfurler/embed-urls",
    } as Record<string, unknown>,
    {
      get(t, k) {
        if (typeof k !== "string") return undefined;
        if (k in t) return t[k];
        warnEndpoint(k);
        return undefined;
      },
    },
  ),
  ChannelTypes: { GUILD_TEXT: 0, DM: 1, GUILD_VOICE: 2, GROUP_DM: 3, GUILD_CATEGORY: 4, GUILD_ANNOUNCEMENT: 5, ANNOUNCEMENT_THREAD: 10, PUBLIC_THREAD: 11, PRIVATE_THREAD: 12, GUILD_STAGE_VOICE: 13, GUILD_DIRECTORY: 14, GUILD_FORUM: 15, GUILD_MEDIA: 16 },
  MessageFlags: { CROSSPOSTED: 1, IS_CROSSPOST: 2, SUPPRESS_EMBEDS: 4, SOURCE_MESSAGE_DELETED: 8, URGENT: 16, HAS_THREAD: 32, EPHEMERAL: 64, LOADING: 128, SUPPRESS_NOTIFICATIONS: 4096, IS_VOICE_MESSAGE: 8192 },
  // packages/discord-types/enums/user.ts
  UserFlags: {
    STAFF: 1 << 0, PARTNER: 1 << 1, HYPESQUAD: 1 << 2, BUG_HUNTER_LEVEL_1: 1 << 3, MFA_SMS: 1 << 4,
    PREMIUM_PROMO_DISMISSED: 1 << 5, HYPESQUAD_ONLINE_HOUSE_1: 1 << 6, HYPESQUAD_ONLINE_HOUSE_2: 1 << 7,
    HYPESQUAD_ONLINE_HOUSE_3: 1 << 8, PREMIUM_EARLY_SUPPORTER: 1 << 9, TEAM_PSEUDO_USER: 1 << 10,
    IS_HUBSPOT_CONTACT: 1 << 11, SYSTEM: 1 << 12, HAS_UNREAD_URGENT_MESSAGES: 1 << 13, BUG_HUNTER_LEVEL_2: 1 << 14,
    UNDERAGE_DELETED: 1 << 15, VERIFIED_BOT: 1 << 16, VERIFIED_DEVELOPER: 1 << 17, CERTIFIED_MODERATOR: 1 << 18,
    BOT_HTTP_INTERACTIONS: 1 << 19, SPAMMER: 1 << 20, DISABLE_PREMIUM: 1 << 21, ACTIVE_DEVELOPER: 1 << 22,
    PROVISIONAL_ACCOUNT: 1 << 23,
  } as Record<string, number>,
  // The Friends page tabs. Equicord finds the module by `PENDING === "PENDING" && ADD_FRIEND`;
  // the other names are the ones its patches match. Plugins add their own (IMPLICIT), so it
  // stays writable.
  FriendsSections: {
    ADD_FRIEND: "ADD_FRIEND", ONLINE: "ONLINE", PENDING: "PENDING", SUGGESTIONS: "SUGGESTIONS", BLOCKED: "BLOCKED",
  } as Record<string, string>,
};
const endpointWarned = new Set<string>();
function warnEndpoint(k: string) {
  if (endpointWarned.has(k)) return;
  endpointWarned.add(k);
  phoenix.log.warn(`[common] Constants.Endpoints.${k} is not known on Phoenix`);
}

// transitionTo("/channels/...") opens the path as a discord:// link (Desktop Phoenix).
export const NavigationRouter = {
  transitionTo: (path: string) => void openDiscordPath(path),
  replaceWith: (path: string) => void openDiscordPath(path),
  transitionToGuild: (guildId: string, channelId?: string) => void openDiscordPath(`/channels/${guildId}${channelId ? `/${channelId}` : ""}`),
  back() {},
  forward() {},
  getHistory: () => ({ location: { pathname: "/channels/@me" } }),
};
export const Clipboard = {
  copy: (text: string) => {
    try {
      phoenix.ui.copy(String(text));
    } catch (e) {
      phoenix.log.warn("[common] Clipboard.copy failed:", String(e));
    }
  },
  SUPPORTS_COPY: true,
};
export { Alerts } from "./alerts";
export { Menu, ContextMenuApi } from "./menu";
export {
  Tooltip,
  TooltipContainer,
  Button,
  Text,
  Forms,
  TextInput,
  TextArea,
  Select,
  SearchableSelect,
  Switch,
  Slider,
  Checkbox,
  RadioGroup,
  Clickable,
  Card,
  Heading,
  Paragraph,
  ModalRoot,
  ModalHeader,
  ModalContent,
  ModalFooter,
  ModalCloseButton,
  ModalSize,
  Modal,
  openModal,
  openModalLazy,
  closeModal,
  closeAllModals,
} from "./components";
export const useStateFromStores = <T>(_stores: unknown[], getter: () => T): T => getter();
// moment.relativeTimeRounding(Math.floor) (DontRoundMyTimestamps) maps to the native tweak that
// rounds Discord's relative times down; any other rounding function puts it back.
let floorRelease: (() => void) | undefined;
function relativeTimeRounding(fn?: unknown): unknown {
  if (fn === undefined) return floorRelease ? Math.floor : Math.round;
  if (typeof fn !== "function") return false;
  if (fn === Math.floor) {
    floorRelease ??= phoenix.ui.floorRelativeTime?.();
    return floorRelease !== undefined;
  }
  floorRelease?.();
  floorRelease = undefined;
  return true;
}
export const moment = new Proxy(stub("moment") as object, {
  get: (t, prop, r) => (prop === "relativeTimeRounding" ? relativeTimeRounding : Reflect.get(t, prop, r)),
});
export const hljs = stub("hljs");
export const lodash = stub("lodash");
export const i18n = { getLocale: () => "en-US", Messages: new Proxy({}, { get: (_t, k) => (typeof k === "string" ? k : undefined) }) } as Record<string, unknown>;
export const GuildRoleStore = stub("GuildRoleStore") as Record<string, unknown>;
export const IconUtils = {
  getUserAvatarURL: (user: { id: string; avatar?: string | null }, canAnimate = false, size = 128) =>
    user?.avatar
      ? `https://cdn.discordapp.com/avatars/${user.id}/${user.avatar}.${canAnimate && user.avatar.startsWith("a_") ? "gif" : "webp"}?size=${size}`
      : "https://cdn.discordapp.com/embed/avatars/0.png",
  getGuildIconURL: ({ id, icon, size = 128 }: { id: string; icon?: string | null; size?: number }) =>
    icon ? `https://cdn.discordapp.com/icons/${id}/${icon}.webp?size=${size}` : undefined,
  getEmojiURL: ({ id, animated, size = 48 }: { id: string; animated?: boolean; size?: number }) =>
    `https://cdn.discordapp.com/emojis/${id}.${animated ? "gif" : "webp"}?size=${size}`,
};
export const DraftType = { ChannelMessage: 0, ThreadSettings: 1, FirstThreadMessage: 2, ApplicationLauncherCommand: 3, Poll: 4, SlashCommand: 5 };
export const UploadManager = { clearAll: () => {}, popFirstFile: () => {} };
export const UploadHandler = stub("UploadHandler") as Record<string, unknown>;
export const UploadAttachmentStore = { getUpload: () => undefined, getUploads: () => [] };
export const UserSettingsActionCreators = {
  FrecencyUserSettingsActionCreators: { getCurrentValue: () => ({}), updateAsync: () => Promise.resolve() },
  PreloadedUserSettingsActionCreators: { getCurrentValue: () => ({}), updateAsync: () => Promise.resolve() },
};
export const OAuth2AuthorizeModal = stub("OAuth2AuthorizeModal");
