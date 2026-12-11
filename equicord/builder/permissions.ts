// SPDX-License-Identifier: GPL-3.0-or-later
// Works out the `// @permissions` line of a desktop build from what its module graph uses.
// Desktop Cindercord hands a plugin only the parts of `phoenix` its line declares, so a build
// without the right words loads empty (no events, no send hooks, no API calls):
//   gateway        flux handlers, FluxDispatcher, the stores (they fill from gateway events,
//                  and phoenix.stores.sql comes with it)
//   discord-read   the stores' warm-up (/users/@me, /channels/<id>) and RestAPI.get
//   discord-write  RestAPI writes, MessageActions, and send hooks or commands that answer late
//                  (the shim sends their message itself through the API)
//   messages       send hooks, commands (their replies use messages.addLocal)
//   http           any fetch() to a third-party host, and @api/AudioPlayer, whose sounds may
//                  come from links or files
// The same scan says whether the plugin should start off (PORT-PLAN 2.6): anything that sends,
// rewrites what you send, writes to the API or talks to another service waits for the user.
// What the scan can't see (extra notifications, say) is in DEFAULT_POLICY, by plugin name.

import type { Graph } from "./graph";
import { RAW } from "./resolve";

export type PermissionWord = "gateway" | "discord-read" | "discord-write" | "messages" | "http";

/** In the order the line lists them. */
const ORDER: PermissionWord[] = ["gateway", "discord-read", "discord-write", "messages", "http"];

export interface PermissionScan {
  permissions: PermissionWord[];
  /** Start off until the user turns it on. */
  defaultOff: boolean;
  /** Why each permission (and the default-off choice) was picked, for logs and the confirm. */
  reasons: string[];
}

// Names a plugin imports from @webpack/common (or reads off it) that need the gateway: Flux
// itself and every store.
const GATEWAY_NAMES = /^(FluxDispatcher|Flux|useStateFromStores|\w+Store)$/;

// `import { A, B as C } from "<spec>"` and `import type`, over the plugin's own TypeScript.
const IMPORT_RE = /import\s+(?:type\s+)?(?:[\w$]+\s*,\s*)?\{([^}]*)\}\s*from\s*["']([^"']+)["']/g;
const STAR_RE = /import\s+\*\s+as\s+([\w$]+)\s+from\s*["']([^"']+)["']/g;

function importedNames(src: string, from: RegExp): Set<string> {
  const names = new Set<string>();
  for (const m of src.matchAll(IMPORT_RE)) {
    if (!from.test(m[2])) continue;
    for (const part of m[1].split(",")) {
      const name = part.replace(/^\s*type\s+/, "").split(/\s+as\s+/)[0].trim();
      if (name) names.add(name);
    }
  }
  // `import * as Common from "@webpack/common"`: the members read off it.
  for (const m of src.matchAll(STAR_RE)) {
    if (!from.test(m[2])) continue;
    const prop = new RegExp(`\\b${m[1].replace(/\$/g, "\\$")}\\.([\\w$]+)`, "g");
    for (const p of src.matchAll(prop)) names.add(p[1]);
  }
  return names;
}

// The names `name` imported from `from` goes by in `src` (`import { A as B }` gives B).
function localNames(src: string, from: RegExp, name: string): string[] {
  const out = new Set<string>();
  for (const m of src.matchAll(IMPORT_RE)) {
    if (!from.test(m[2])) continue;
    for (const part of m[1].split(",")) {
      const [orig, alias] = part.replace(/^\s*type\s+/, "").split(/\s+as\s+/).map((x) => x.trim());
      if (orig === name) out.add(alias || orig);
    }
  }
  return [...out];
}

// MessageActions methods that write nothing to Discord.
const MESSAGE_ACTION_READS = new Set(["fetchMessages"]);
const MESSAGE_ACTION_LOCAL = new Set(["receiveMessage"]);
const MESSAGE_ACTION_VIEW = new Set(["getSendMessageOptionsForReply", "jumpToMessage", "startEditMessage", "endEditMessage"]);

// What a file does with MessageActions. `locals` are the names it imported the shim's object
// under; a `MessageActions.x` call on an object of that name from anywhere else (findByProps,
// a star import) counts too.
function messageActionsUse(src: string, locals: string[]): { writes: boolean; reads: boolean; local: boolean } {
  const use = { writes: false, reads: false, local: false };
  const body = src.replace(new RegExp(IMPORT_RE.source, "g"), " ");
  for (const name of new Set(["MessageActions", ...locals])) {
    const imported = locals.includes(name);
    const re = new RegExp(String.raw`(?<![\w$])${name.replace(/\$/g, "\\$")}(?![\w$])(\s*\??\.\s*([\w$]+))?`, "g");
    for (const m of body.matchAll(re)) {
      const method = m[2];
      if (!method) {
        // A bare mention of the imported object: passed on, destructured or indexed.
        if (imported) use.writes = true;
        continue;
      }
      if (MESSAGE_ACTION_READS.has(method)) use.reads = true;
      else if (MESSAGE_ACTION_LOCAL.has(method)) use.local = true;
      else if (!MESSAGE_ACTION_VIEW.has(method)) use.writes = true;
    }
  }
  return use;
}

// Strips comments, so a commented-out fetch() or an example in a doc comment asks for nothing.
// Strings stay: they rarely look like calls, and cutting them risks eating code after a URL.
function code(src: string): string {
  return src.replace(/\/\*[\s\S]*?\*\//g, " ").replace(/(^|[^:"'`\\])\/\/[^\n]*/g, "$1");
}

// Index just past the string literal that opens at `at` (quote, apostrophe or backtick).
function skipString(src: string, at: number): number {
  const quote = src[at];
  let i = at + 1;
  while (i < src.length && src[i] !== quote) i += src[i] === "\\" ? 2 : 1;
  return i + 1;
}

// Index just past the bracket that closes the one at `at`, skipping string literals.
function closing(src: string, at: number): number {
  const open = src[at];
  const close = open === "(" ? ")" : open === "{" ? "}" : "]";
  let depth = 0;
  let i = at;
  while (i < src.length) {
    const c = src[i];
    if (c === '"' || c === "'" || c === "`") {
      i = skipString(src, i);
      continue;
    }
    if (c === open) depth++;
    else if (c === close && --depth === 0) return i + 1;
    i++;
  }
  return src.length;
}

const NO_VALUE = /^(?:void\b|undefined\b|null\b|[;}]|$)/;

// Whether some command `execute` may hand back a value. The shim posts any returned string or
// object with `content` as the user, whatever shape builds it, so an arrow with an expression
// body or a `return <value>` in the body counts (a `return` in a callback inside it too).
function executeMayReturn(src: string): boolean {
  for (const m of src.matchAll(/\bexecute(?![\w$])\s*(?::\s*)?(?=[(\w$])/g)) {
    if (functionMayReturn(src, m.index + m[0].length, true)) return true;
  }
  return false;
}

// Whether the function written at `at` (an arrow, `function`, or a method's parameter list) may
// return a value. With `follow`, a bare name is looked up once as a function defined in `src`.
function functionMayReturn(src: string, at: number, follow: boolean): boolean {
  let i = at;
  const lead = /^(?:async\b\s*)?(?:function\b\s*[\w$]*\s*)?/.exec(src.slice(i));
  if (lead) i += lead[0].length;
  if (src[i] === "(") i = closing(src, i);
  else {
    const name = /^[\w$]+/.exec(src.slice(i));
    if (!name) return false;
    i += name[0].length;
    while (/\s/.test(src[i] ?? "")) i++;
    // `execute: handler`: the function defined elsewhere under that name.
    if (!src.startsWith("=>", i)) {
      if (!follow) return false;
      const id = name[0].replace(/\$/g, "\\$");
      const def = new RegExp(String.raw`(?:\bfunction\s*\*?\s*${id}\s*(?=\()|\b(?:const|let|var)\s+${id}\s*(?::[^=]+)?=\s*)`).exec(src);
      return !!def && functionMayReturn(src, def.index + def[0].length, false);
    }
  }
  while (/\s/.test(src[i] ?? "")) i++;
  // A return type annotation, up to the arrow or the body.
  if (src[i] === ":") {
    const rest = src.slice(i).search(/=>|\{/);
    if (rest < 0) return false;
    i += rest;
  }
  if (src.startsWith("=>", i)) {
    i += 2;
    while (/\s/.test(src[i] ?? "")) i++;
    if (src[i] !== "{") return !NO_VALUE.test(src.slice(i));
  }
  // Not a definition (a call such as `cmd.execute(a);`).
  if (src[i] !== "{") return false;
  const body = src.slice(i + 1, closing(src, i) - 1);
  for (const r of body.matchAll(/\breturn\b[ \t]*/g)) {
    // A `return` that ends its line returns nothing.
    if (!NO_VALUE.test(body.slice(r.index + r[0].length).replace(/^\s*\n[\s\S]*/, ""))) return true;
  }
  return false;
}

// Plugins whose default PORT-PLAN 2.6 decides by what they do, where the scan can't see it:
// `off` starts the plugin off whatever the scan found, `on` keeps it on (only for plugins the
// scan has nothing against). Keyed by the plugin's Equicord name.
const DEFAULT_POLICY: Record<string, { on: boolean; why: string }> = {
  // Extra notifications or opening things by itself, on top of Discord's own.
  MessageNotifier: { on: false, why: "adds its own notifications on top of Discord's" },
  PingNotifications: { on: false, why: "adds its own notifications on top of Discord's" },
  ToastNotifications: { on: false, why: "adds its own notifications on top of Discord's" },
  HopOn: { on: false, why: "opens web pages by itself when a message matches" },
  AutoJumpToMessage: { on: false, why: "switches channels by itself on new messages" },
  // Blocks analytics; Equicord makes it required.
  NoTrack: { on: true, why: "blocks Discord's analytics" },
};

/** The plugin's default after PORT-PLAN 2.6's per-plugin choices; `scan` is left as it is. */
export function applyDefaultPolicy(scan: PermissionScan, name: string): PermissionScan {
  const rule = Object.prototype.hasOwnProperty.call(DEFAULT_POLICY, name) ? DEFAULT_POLICY[name] : undefined;
  if (!rule) return scan;
  if (rule.on) {
    if (scan.defaultOff) return scan;
    return { ...scan, reasons: [...scan.reasons, `on by default: ${rule.why}`] };
  }
  if (scan.defaultOff) return scan;
  return { ...scan, defaultOff: true, reasons: [...scan.reasons, `off by default: ${rule.why}`] };
}

const COMMON = /^@webpack\/common$/;
const DISCORD_UTILS = /^@utils\/discord$/;
const BADGES = /^@api\/Badges$/;
const MESSAGE_UPDATER = /^@api\/MessageUpdater$/;
const USER_SETTINGS = /^@api\/UserSettings$/;
const AUDIO_PLAYER = /^@api\/AudioPlayer$/;
const COMMANDS = /^@api\/Commands$/;
const MESSAGE_EVENTS = /^@api\/MessageEvents$/;

/** The permissions and default state the plugin in `g` needs on desktop Cindercord. */
export function scanPermissions(g: Graph): PermissionScan {
  const want = new Set<PermissionWord>();
  const reasons: string[] = [];
  let off = false;
  const need = (word: PermissionWord, why: string) => {
    if (!want.has(word)) reasons.push(`${word}: ${why}`);
    want.add(word);
  };
  const startOff = (why: string) => {
    if (!off) reasons.push(`off by default: ${why}`);
    off = true;
  };

  for (const [path, rec] of g.files) {
    // Text pulled in with file:// is data, not code.
    if (path.startsWith(RAW) || !/\.(tsx?|jsx?)$/.test(path)) continue;
    const src = code(rec.src);
    const where = path.replace(/^src\//, "");

    const common = importedNames(src, COMMON);
    for (const name of common) {
      if (GATEWAY_NAMES.test(name)) {
        need("gateway", `${where} uses ${name}`);
        // The stores fill the current user and DM channels through the API.
        if (/Store$/.test(name) || name === "useStateFromStores") need("discord-read", `${where} reads ${name}`);
      }
    }
    if (common.has("RestAPI") || /\bRestAPI\./.test(src)) {
      need("discord-read", `${where} uses RestAPI`);
      if (/\bRestAPI\.(post|put|patch|del|delete)\b/.test(src)) {
        need("discord-write", `${where} writes through RestAPI`);
        startOff(`${where} changes things on Discord`);
      }
    }
    // MessageActions: only calls that send, edit or delete make a sender. A read
    // (fetchMessages) needs discord-read, a local echo (receiveMessage) needs messages, and
    // helpers that only move the view write nothing. Any other use (an unknown method, the
    // object passed on or destructured) counts as a sender.
    const actions = messageActionsUse(src, common.has("MessageActions") ? localNames(src, COMMON, "MessageActions") : []);
    if (actions.writes) {
      need("discord-write", `${where} uses MessageActions`);
      startOff(`${where} sends or edits messages`);
    }
    if (actions.reads) need("discord-read", `${where} fetches messages`);
    if (actions.local) need("messages", `${where} shows local messages`);

    // definePlugin({ flux: { EVENT() {} } }).
    if (/\bflux\s*:\s*\{/.test(src)) need("gateway", `${where} has flux handlers`);

    const commands = importedNames(src, COMMANDS);
    if (commands.size || /\bcommands\s*:\s*\[/.test(src)) {
      need("messages", `${where} has commands`);
      // Only BUILT_IN_TEXT commands (the default) have their reply sent; a file whose every
      // command is BUILT_IN only shows local replies.
      const executes = src.match(/\bexecute\s*[:(]/g)?.length ?? 0;
      const local = src.match(/\binputType\s*:\s*(?:ApplicationCommandInputType\.BUILT_IN|0)(?![\w$])/g)?.length ?? 0;
      if (!executes || local < executes) {
        // A command that answers from a promise has its reply sent by the shim, through the API.
        if (/\basync\s+execute\b|\bexecute\s*:\s*async\b|\bexecute\s*\([^)]*\)\s*:\s*Promise/.test(src)) {
          need("discord-write", `${where} has a command that answers later`);
          startOff(`${where} has a command that may post as you`);
        }
        // A returned string or `{ content }`, however it is built, goes to the channel as you.
        if (executeMayReturn(src)) {
          startOff(`${where} has a command that posts as you`);
        }
      }
    }

    const events = importedNames(src, MESSAGE_EVENTS);
    const preSend = [...events].some((n) => /PreSend|PreEdit/.test(n)) || /\bonBeforeMessage(Send|Edit)\s*[(:]/.test(src);
    if (preSend) {
      need("messages", `${where} changes messages before they go out`);
      // An async listener holds the send; the shim sends the message itself afterwards.
      need("discord-write", `${where} may send a held message itself`);
      startOff(`${where} rewrites what you send`);
    }

    // @utils/discord: sendMessage goes out through the API; profile lookups read it.
    const discordUtils = importedNames(src, DISCORD_UTILS);
    if (discordUtils.has("sendMessage")) {
      need("discord-write", `${where} sends messages`);
      startOff(`${where} sends messages`);
    }
    if (discordUtils.has("fetchUserProfile")) need("discord-read", `${where} reads profiles`);
    if (discordUtils.has("openPrivateChannel") || common.has("ChannelActionCreators")) {
      need("discord-read", `${where} looks up DMs`);
      need("discord-write", `${where} may open a DM`);
      // Opening a DM the account has no channel for creates one (POST /users/@me/channels),
      // and a flux handler can do that with no click: an account write, so it starts off.
      startOff(`${where} may create DMs on your account`);
    }
    // Local messages: made-up bot messages and edits to how a message shows on this device.
    if (/findByCodeLazy\(\s*['"]username:"Clyde"['"]\s*\)|findByCode\(\s*['"]username:"Clyde"/.test(src) || importedNames(src, MESSAGE_UPDATER).has("updateMessage")) {
      need("messages", `${where} shows local messages`);
    }
    // Friend invites are made and revoked through the API.
    if (/findByProps(?:Lazy)?\(\s*["'](?:createFriendInvite|getAllFriendInvites|revokeFriendInvites)["']/.test(src)) {
      need("discord-read", `${where} lists friend invites`);
      need("discord-write", `${where} creates friend invites`);
      startOff(`${where} creates invites on your account`);
    }
    // Profile badges are merged into profile replies (phoenix.discord.onResponse).
    if (importedNames(src, BADGES).has("addProfileBadge") || /userProfileBadges?\s*:/.test(src)) {
      need("discord-write", `${where} adds profile badges`);
    }
    // Account settings (your status): reading them comes from the gateway; changing them is off.
    if (importedNames(src, USER_SETTINGS).size) {
      need("gateway", `${where} reads account settings`);
      if (/\.updateSetting\s*\(/.test(src)) startOff(`${where} changes your account settings`);
    }
    if (/addInterceptor\s*\(/.test(src)) need("gateway", `${where} intercepts gateway events`);
    // Analytics patches (NoTrack) become request blocks (phoenix.discord.onRequest).
    if (/find\s*:\s*(?:'"AnalyticsTrackingStore"'|["']AnalyticsActionHandlers\.handle["']|["']\.METRICS_V2["'])/.test(src)) {
      need("discord-write", `${where} blocks analytics`);
    }

    // The host's player reads links and files only for plugins with `http`.
    if (importedNames(src, AUDIO_PLAYER).size) need("http", `${where} plays sounds from links or files`);
    if (/(^|[^\w$.])fetch\s*\(/.test(src)) {
      need("http", `${where} calls fetch()`);
      startOff(`${where} talks to a web service`);
    }
  }

  const permissions = ORDER.filter((word) => want.has(word));
  return { permissions, defaultOff: off, reasons };
}
