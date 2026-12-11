// SPDX-License-Identifier: GPL-3.0-or-later
// RestAPI + MessageActions -> phoenix.discord (Discord's own HTTP client, app session headers).
// Equicord: RestAPI.get({url,query,body}).then(r => r.body). We map to {ok,status,body,text}.
// Like Discord's, RestAPI rejects with that result when the answer is not a success, so a
// plugin's .catch or try/catch runs on a refused request. restRequest resolves either way, for
// the shim's own callers that look at `ok` themselves.

import { pressRowAction, state } from "./state";
import { rememberFetched } from "./stores";

interface RestOpts {
  url: string;
  query?: Record<string, unknown>;
  body?: unknown;
  headers?: Record<string, string>;
}
interface RestResult {
  ok: boolean;
  status: number;
  body: unknown;
  text: string;
}

function withQuery(url: string, query?: Record<string, unknown>): string {
  if (!query) return url;
  const q = Object.entries(query)
    .filter(([, v]) => v !== undefined && v !== null)
    .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`)
    .join("&");
  return q ? `${url}${url.includes("?") ? "&" : "?"}${q}` : url;
}

export async function restRequest(method: "get" | "post" | "put" | "patch" | "delete", o: RestOpts): Promise<RestResult> {
  const path = withQuery(o.url, o.query);
  // Never hand pu's Rust bindings an explicit `undefined` (it rejects those); leave the arg out instead.
  // A body-less write goes through request(), which takes its headers (an audit-log reason, say)
  // without inventing a body.
  const init = o.headers ? { headers: o.headers } : {};
  const res =
    method === "get"
      ? await phoenix.discord.get(path, init)
      : method === "delete"
        ? await phoenix.discord.delete(path, init)
        : o.body === undefined
          ? await phoenix.discord.request(path, { ...init, method: method.toUpperCase() })
          : await phoenix.discord[method](path, o.body as object | string, init);
  let body: unknown;
  const text = res.text();
  try {
    body = text ? JSON.parse(text) : undefined;
  } catch {
    body = text;
  }
  return { ok: res.ok, status: res.status, body, text };
}

async function call(method: "get" | "post" | "put" | "patch" | "delete", o: RestOpts): Promise<RestResult> {
  const result = await restRequest(method, o);
  if (!result.ok) throw result;
  return result;
}

export const RestAPI = {
  get: (o: RestOpts) => call("get", o),
  post: (o: RestOpts) => call("post", o),
  put: (o: RestOpts) => call("put", o),
  patch: (o: RestOpts) => call("patch", o),
  del: (o: RestOpts) => call("delete", o),
  delete: (o: RestOpts) => call("delete", o),
};
export default RestAPI;

function snowflake(): string {
  // Discord accepts any unique nonce; a timestamp-based value is fine for dedupe.
  return String(Date.now());
}

// The client's send options in Discord's API names.
function sendOptions(extra: object | undefined): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries((extra ?? {}) as Record<string, unknown>)) {
    if (v === undefined) continue;
    if (k === "messageReference") out.message_reference = v;
    else if (k === "allowedMentions") out.allowed_mentions = v;
    else if (k === "stickerIds") {
      if (Array.isArray(v) && v.length) out.sticker_ids = v;
    } else if (k === "attachmentsToUpload") {
      if (Array.isArray(v) && v.length) phoenix.log.warn("[MessageActions] attachments can't be sent this way on Phoenix; sending the text only");
    } else if (k === "poll") out.poll = v;
    else out[k] = v;
  }
  return out;
}

type Sent = Awaited<ReturnType<typeof phoenix.discord.post>>;

/**
 * Posts a message. Rejects with a plain reason when the network fails or Discord refuses it,
 * instead of resolving like a success.
 */
async function postMessage(channelId: string, message: { content: string; tts?: boolean; flags?: number }, extra?: object): Promise<Sent> {
  let res: Sent;
  try {
    res = await phoenix.discord.post(`/channels/${channelId}/messages`, {
      content: message.content,
      tts: message.tts ?? false,
      nonce: snowflake(),
      ...(typeof message.flags === "number" ? { flags: message.flags } : {}),
      ...sendOptions(extra),
    });
  } catch (e) {
    const reason = e instanceof Error ? e.message : String(e);
    phoenix.log.warn("[Send] the request failed:", reason);
    throw new Error(unreachableBecause(e, reason));
  }
  if (res && res.ok === false) {
    let text = "";
    try {
      text = typeof res.text === "function" ? res.text() : "";
    } catch {
      text = "";
    }
    throw new Error(refusedBecause(Number(res.status) || 0, text));
  }
  return res;
}

export const MessageActions = {
  // A send Discord refuses or that never arrives shows the user a local notice with the text,
  // as Discord marks a failed message, and rejects so the plugin's follow-up does not run.
  async sendMessage(channelId: string, message: { content: string; tts?: boolean; flags?: number }, _waitForChannelReady?: boolean, extra?: object) {
    try {
      return await postMessage(channelId, message, extra);
    } catch (e) {
      reportUnsent(channelId, String(message?.content ?? ""), e);
      throw e;
    }
  },
  // Like Discord's, it loads what it fetched into MessageStore.
  fetchMessages(o: { channelId: string; limit?: number; before?: string; after?: string }) {
    return restRequest("get", { url: `/channels/${o?.channelId}/messages`, query: { limit: o?.limit ?? 50, before: o?.before, after: o?.after } }).then((r) => {
      if (r.ok && o?.channelId) rememberFetched(o.channelId, r.body);
      return r.ok;
    });
  },
  // The send options for a reply PendingReplyStore holds, in sendMessage's `extra` shape.
  getSendMessageOptionsForReply(reply?: { message?: { id?: string; channel_id?: string }; channel?: { id?: string; guild_id?: string | null }; shouldMention?: boolean } | null) {
    if (!reply?.message?.id) return {};
    const message = reply.message;
    return {
      messageReference: {
        ...(reply.channel?.guild_id ? { guild_id: reply.channel.guild_id } : {}),
        channel_id: message.channel_id ?? reply.channel?.id,
        message_id: message.id,
      },
      ...(reply.shouldMention === false ? { allowedMentions: { parse: ["users", "roles", "everyone"], replied_user: false } } : {}),
    };
  },
  editMessage(channelId: string, messageId: string, message: { content: string }) {
    return phoenix.discord.patch(`/channels/${channelId}/messages/${messageId}`, { content: message.content });
  },
  deleteMessage(channelId: string, messageId: string) {
    return phoenix.discord.delete(`/channels/${channelId}/messages/${messageId}`);
  },
  receiveMessage(channelId: string, message: { content: string }) {
    // Local-only echo.
    return phoenix.messages.addLocal(channelId, message.content);
  },
  _sendMessage(channelId: string, message: { content: string }) {
    return this.sendMessage(channelId, message);
  },
  // Opens the edit box: from a message click listener the clicked row's own Edit, elsewhere
  // nothing Phoenix can reach.
  startEditMessage(_channelId: string, _messageId: string, _content?: string) {
    if (!pressRowAction("message.actions.edit")) phoenix.log.warn("[MessageActions] startEditMessage only works from a message click");
  },
  endEditMessage() {},
};

// Plain words for why Discord refused a message, from its status and its error body.
function refusedBecause(status: number, text: string): string {
  let said = "";
  try {
    const body = text ? JSON.parse(text) : undefined;
    if (body && typeof body.message === "string") said = body.message;
  } catch {
    // Not JSON: the status alone says enough.
  }
  const why =
    status === 429
      ? "you are sending too fast, wait a moment"
      : status === 403
        ? "you can't send there right now (slowmode or no permission)"
        : status === 400
          ? "Discord refused it (it may be too long)"
          : status === 401
            ? "you are signed out"
            : `Discord answered with error ${status}`;
  return said && status !== 429 ? `${why}: ${said}` : why;
}

/**
 * Plain words for a request pu could not make. Its own text names API paths and engine details
 * (it goes to the log instead): a timeout, the HTTP client's error, no session or bridge yet, or
 * the plugin's cap on waiting work (a RangeError).
 */
function unreachableBecause(error: unknown, reason: string): string {
  if (error instanceof RangeError || /too many/i.test(reason)) return "too much was waiting to send, try again in a moment";
  if (/no answer in/i.test(reason)) return "Discord did not answer in time";
  if (/no session|bridge is not up/i.test(reason)) return "the app was still starting up";
  return "your phone could not reach Discord (check your connection)";
}

/**
 * Sends a message the shim sends itself after cancelling Discord's own send (a delayed send, an
 * async command's reply), so Discord's failed-to-send UI never sees it. Rejects with a plain
 * reason when the network fails or Discord refuses it, instead of resolving like a success.
 */
export async function sendOrFail(channelId: string, content: string): Promise<void> {
  await postMessage(channelId, { content });
}

/**
 * Shows the user, on this device only, a message the shim could not send, with its text so it
 * can be copied and sent again.
 */
export function reportUnsent(channelId: string, content: string, error: unknown): void {
  const reason = error instanceof Error ? error.message : String(error);
  phoenix.log.error("[Send] a message sent later failed:", reason);
  if (!channelId) return;
  try {
    phoenix.messages.addLocal(channelId, `Your message was not sent, because ${reason}. Here it is so you can copy it:\n${content}`, {
      author: "Clyde",
    });
  } catch (e) {
    phoenix.log.error("[Send] could not show the unsent message:", String(e));
  }
}

export const SnowflakeUtils = {
  fromTimestamp: (ts: number) => String((BigInt(ts - 1420070400000) << 22n)),
  extractTimestamp: (id: string) => Number((BigInt(id) >> 22n) + 1420070400000n),
};

// Current-channel helper some plugins use.
export function getCurrentChannelId(): string | undefined {
  return state.selectedChannelId ?? undefined;
}
