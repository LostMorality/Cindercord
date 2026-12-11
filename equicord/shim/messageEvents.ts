// SPDX-License-Identifier: GPL-3.0-or-later
// @api/MessageEvents -> phoenix.messages.onSend / UI accessories.
// Equicord's MessageObject on send: { content }. Listeners may mutate it in place, return
// `{ cancel: true }` (current Equicord) or `false` (older plugins), sync or from a promise.

import { reportUnsent, sendOrFail } from "./rest";
import { onCleanup } from "./runtime";
import { duringRowPress, duringSend, NEED_REPLY, type PendingReply } from "./state";
import { channelOf, MessageStore, noteContext } from "./stores";
import { fromContext } from "./message";

export interface MessageObject {
  content: string;
  // Equicord also exposes validNonShortcutEmojis etc.; we only carry content on Phoenix.
  [k: string]: unknown;
}

export type SendListener = (
  channelId: string,
  messageObj: MessageObject,
  extra?: Record<string, unknown>,
) => SendResult | Promise<SendResult>;
type SendResult = void | false | { cancel?: boolean };
export type EditListener = (channelId: string, messageId: string, messageObj: MessageObject) => unknown;

const sendListeners = new Set<SendListener>();
const editListeners = new Set<EditListener>();

export function cancels(result: unknown): boolean {
  return result === false || (!!result && typeof result === "object" && (result as { cancel?: unknown }).cancel === true);
}

export function isThenable(value: unknown): value is PromiseLike<unknown> {
  return !!value && (typeof value === "object" || typeof value === "function") && typeof (value as { then?: unknown }).then === "function";
}

/**
 * Hands a message this plugin sends later itself to pu's send hooks: every plugin's, or with
 * `afterOwn` the ones registered after this plugin's (the ones cancelling the original send kept
 * from running). With `inRequest` the text goes into a held send's request rather than a new
 * one, so the other plugins may hold that request too. The text to send, or false when a hook
 * cancelled it or sends it itself.
 */
export function runSendHooks(text: string, channelId: string, afterOwn: boolean, inRequest = false): string | false {
  const run = (phoenix.messages as { runSendHooks?: (t: string, c: string | null, a?: boolean, r?: boolean) => unknown })
    .runSendHooks;
  if (typeof run !== "function") return text;
  try {
    const out = run(text, channelId || null, afterOwn, inRequest);
    return out === false ? false : typeof out === "string" ? out : text;
  } catch (e) {
    phoenix.log.error("[MessageEvents] other plugins' send hooks failed:", String(e));
    return false;
  }
}

// pu's send hook is synchronous, so a listener that answers with a promise can't hold the send
// there. The send goes on to the request instead, and a request hook on POST
// /channels/:id/messages holds it (desktop waits for a promise) until that listener and the rest
// have run, the way Equicord awaits them. Only `content` is changed, so replies, attachments,
// stickers, flags and the nonce stay as the client built them. A cancel drops the request.
// A listener that asks whether the send is a reply (PendingReplyStore, the reply bar) is held the
// same way: pu's send hook doesn't say, the request's message_reference does.
type Settled = string | false | undefined; // new text, cancelled, or unchanged

/** Calls `l` for the send, with its reply known (or null when it can't be known). */
function call(l: SendListener, channelId: string, msg: MessageObject, reply: PendingReply | null): unknown {
  return duringSend(channelId, reply, () => l(channelId, msg, {}));
}

/**
 * Runs `from` (its first listener already called, with `pending` its result, when given) with the
 * send's reply known, and says what to do with the send.
 */
async function settle(
  from: SendListener[],
  pending: PromiseLike<unknown> | undefined,
  channelId: string,
  msg: MessageObject,
  passed: string | null,
  reply: PendingReply | null,
): Promise<Settled> {
  for (let i = 0; i < from.length; i++) {
    try {
      let r: unknown;
      try {
        r = await (i === 0 && pending ? pending : call(from[i], channelId, msg, reply));
      } catch (e) {
        // An async listener that asked about the reply before it was known: run it again now.
        if (e !== NEED_REPLY || !(i === 0 && pending)) throw e;
        r = await call(from[i], channelId, msg, reply);
      }
      if (cancels(r)) {
        phoenix.log.info("[MessageEvents] send cancelled by a plugin");
        return false;
      }
    } catch (e) {
      phoenix.log.error("[MessageEvents] send listener failed:", String(e));
    }
  }
  if (typeof msg.content !== "string" || msg.content === passed) return undefined;
  // The other plugins' send hooks already ran on the text passed on; the new text replaces it,
  // so the ones after this plugin see it too. A held send's text goes into its own request, which
  // a later plugin holding the same send then holds again for the new text, keeping the reply and
  // attachments instead of posting the text alone.
  const content = runSendHooks(msg.content, channelId, true, passed !== null);
  if (content === false) {
    phoenix.log.info("[MessageEvents] held send cancelled by another plugin");
    return false;
  }
  return content;
}

interface Held {
  at: number;
  /** Runs the rest of the listeners once the request shows the send's reply. */
  start(reply: PendingReply | null): Promise<Settled>;
}
// The held send per channel: the request for it follows its onSend call straight away.
const held = new Map<string, Held>();
const HELD_FOR_MS = 5000;
const SEND_PATH = /^\/channels\/(\d+)\/messages$/;
let requestHook: false | (() => void) | undefined;

/** The reply a send's request body answers, or null when it is not a reply. */
export function replyOf(channelId: string, body: Record<string, unknown> | null | undefined): PendingReply | null {
  const ref = body?.message_reference as { message_id?: unknown; channel_id?: unknown; guild_id?: unknown; type?: unknown } | undefined;
  // Type 1 is a forward, not a reply.
  if (!ref || typeof ref !== "object" || ref.message_id == null || (ref.type != null && Number(ref.type) !== 0)) return null;
  const id = String(ref.message_id);
  const inChannel = ref.channel_id != null ? String(ref.channel_id) : channelId;
  const guildId = ref.guild_id != null ? String(ref.guild_id) : undefined;
  const message = (MessageStore.getMessage(inChannel, id) as PendingReply["message"] | undefined) ?? { id, channel_id: inChannel };
  const mentions = body?.allowed_mentions as { replied_user?: unknown } | undefined;
  return {
    channel: channelOf(channelId, guildId),
    message,
    shouldMention: mentions?.replied_user !== false,
    showMentionToggle: true,
  };
}

// Text left empty with nothing else to send: Discord would refuse it, so the send is dropped.
function nothingLeft(body: Record<string, unknown>): boolean {
  const has = (k: string) => Array.isArray(body[k]) && (body[k] as unknown[]).length > 0;
  return !has("attachments") && !has("sticker_ids") && !has("embeds") && !body.poll;
}

function wireHeldSends(): boolean {
  if (requestHook !== undefined) return requestHook !== false;
  const onRequest = (phoenix.discord as { onRequest?: Phoenix.Discord["onRequest"] } | undefined)?.onRequest;
  if (typeof onRequest !== "function") {
    requestHook = false;
    return false;
  }
  try {
    const remover = onRequest({ method: "POST", pathPrefix: "/channels/", pathSuffix: "/messages" }, (req) => {
      const m = SEND_PATH.exec(req.path.replace(/\?.*$/, ""));
      if (!m) return undefined;
      const h = held.get(m[1]);
      if (!h) return undefined;
      held.delete(m[1]);
      if (Date.now() - h.at > HELD_FOR_MS) return undefined;
      const body = req.json<Record<string, unknown>>();
      const json = body && typeof body === "object" ? body : null;
      return h.start(replyOf(m[1], json)).then((v): Phoenix.RequestHookResult => {
        if (v === false) return false;
        if (v === undefined) return undefined;
        if (!json) {
          phoenix.log.warn("[MessageEvents] held send went out unchanged: body is not JSON");
          return undefined;
        }
        if (!v && nothingLeft(json)) {
          phoenix.log.info("[MessageEvents] held send dropped: a plugin left it empty");
          return false;
        }
        phoenix.log.info(`[MessageEvents] held send rewritten to ${v.length} chars`);
        return { body: { ...json, content: v } };
      });
    });
    requestHook = () => {
      try {
        remover();
      } catch { /* already gone */ }
    };
    onCleanup(() => {
      if (requestHook) requestHook();
      requestHook = undefined;
      held.clear();
    });
    return true;
  } catch (e) {
    phoenix.log.warn("[MessageEvents] async send listeners can't hold sends:", String(e));
    requestHook = false;
    return false;
  }
}

// Older pu without request hooks: cancel the send and post the text once the listeners are done.
// The send's reply can't be seen there, so it counts as none.
async function finishLater(from: SendListener[], pending: PromiseLike<unknown> | undefined, channelId: string, msg: MessageObject): Promise<void> {
  const v = await settle(from, pending, channelId, msg, null, null);
  if (v === false || v === undefined) return;
  if (!channelId || !v) {
    phoenix.log.warn("[MessageEvents] delayed send dropped: no channel or no text");
    return;
  }
  try {
    await sendOrFail(channelId, v);
    phoenix.log.info(`[MessageEvents] delayed send done, ${v.length} chars`);
  } catch (e) {
    reportUnsent(channelId, v, e);
  }
}

let wired = false;
function wire() {
  if (wired) return;
  wired = true;
  const canHold = wireHeldSends();
  // One pu interceptor drives every registered pre-send listener.
  const remove = phoenix.messages.onSend((text, ctx) => {
    // A send from the message box is in the open channel; a plugin's own may go anywhere.
    if (!ctx.fromPlugin) noteContext(ctx);
    const msg: MessageObject = { content: text };
    const channelId = ctx.channelId ?? "";
    if (channelId) held.delete(channelId);
    const listeners = [...sendListeners];
    // A plugin's own send (runSendHooks) goes out as a plugin request, which the request hook
    // never sees, so it can't be held.
    const holdable = canHold && !!channelId && !ctx.fromPlugin;
    // The reply, once a listener asked and it could not be held: none, as far as we can tell.
    let reply: PendingReply | null | undefined;
    for (let i = 0; i < listeners.length; i++) {
      let r: unknown;
      try {
        r = duringSend(channelId, reply, () => listeners[i](channelId, msg, {}));
      } catch (e) {
        if (e === NEED_REPLY) {
          if (holdable) {
            const passed = typeof msg.content === "string" ? msg.content : text;
            const rest = listeners.slice(i);
            held.set(channelId, { at: Date.now(), start: (known) => settle(rest, undefined, channelId, msg, passed, known) });
            return passed;
          }
          reply = null;
          i--;
          continue;
        }
        phoenix.log.error("[MessageEvents] send listener failed:", String(e));
        continue;
      }
      if (isThenable(r)) {
        const rest = listeners.slice(i);
        if (holdable) {
          const passed = typeof msg.content === "string" ? msg.content : text;
          held.set(channelId, { at: Date.now(), start: (known) => settle(rest, r as PromiseLike<unknown>, channelId, msg, passed, known) });
          return passed;
        }
        // No way to hold the request: an empty message (attachments only) goes out as is
        // rather than being dropped.
        if (!text) return msg.content;
        void finishLater(rest, r, channelId, msg);
        return false;
      }
      if (cancels(r)) {
        phoenix.log.info("[MessageEvents] send cancelled by a plugin");
        return false;
      }
    }
    // Lengths only: never log message text.
    phoenix.log.info(
      `[MessageEvents] send seen, ${msg.content === text ? "unchanged" : `rewritten ${text.length} -> ${msg.content.length} chars`}`,
    );
    return msg.content;
  });
  onCleanup(remove);
}

export function addPreSendListener(listener: SendListener): SendListener {
  wire();
  sendListeners.add(listener);
  return listener;
}
export function removePreSendListener(listener: SendListener): boolean {
  return sendListeners.delete(listener);
}
// Edits: Discord's client edits a message with PATCH /channels/:id/messages/:id. The request is
// held while the listeners run (desktop waits for a promise, up to 60 s), and goes out with the
// content they left. A listener that cancels drops the edit.
let editHook: (() => void) | undefined;
const EDIT_PATH = /^\/channels\/(\d+)\/messages\/(\d+)$/;

function wireEdits() {
  if (editHook) return;
  const onRequest = (phoenix.discord as { onRequest?: Phoenix.Discord["onRequest"] } | undefined)?.onRequest;
  if (typeof onRequest !== "function") {
    phoenix.log.warn("[MessageEvents] edit listeners need a newer Phoenix");
    return;
  }
  let remover: Phoenix.Remover;
  try {
    remover = onRequest({ method: "PATCH", pathPrefix: "/channels/", pathIncludes: "/messages/" }, (req) => {
      if (!editListeners.size) return undefined;
      const m = EDIT_PATH.exec(req.path.replace(/\?.*$/, ""));
      if (!m) return undefined;
      const body = req.json<Record<string, unknown>>();
      if (!body || typeof body.content !== "string") return undefined;
      const [, channelId, messageId] = m;
      const msg: MessageObject = { ...body, content: body.content };
      const before = msg.content;
      const listeners = [...editListeners];
      const finish = (): Phoenix.RequestHookResult => (msg.content === before ? undefined : { body: { ...body, content: msg.content } });
      const runFrom = (i: number): Phoenix.RequestHookResult | Promise<Phoenix.RequestHookResult> => {
        for (; i < listeners.length; i++) {
          let r: unknown;
          try {
            r = listeners[i](channelId, messageId, msg);
          } catch (e) {
            phoenix.log.error("[MessageEvents] an edit listener failed:", String(e));
            continue;
          }
          if (isThenable(r)) {
            const next = i + 1;
            return Promise.resolve(r).then(
              (v) => (cancels(v) ? false : runFrom(next)),
              (e) => {
                phoenix.log.error("[MessageEvents] an edit listener failed:", String(e));
                return runFrom(next);
              },
            );
          }
          if (cancels(r)) return false;
        }
        return finish();
      };
      return runFrom(0);
    });
  } catch (e) {
    phoenix.log.warn("[MessageEvents] edit listeners can't run:", String(e));
    return;
  }
  editHook = () => {
    try {
      remover();
    } catch { /* already gone */ }
    editHook = undefined;
  };
  onCleanup(() => editHook?.());
}

export function addPreEditListener(listener: EditListener): EditListener {
  editListeners.add(listener);
  wireEdits();
  return listener;
}
export function removePreEditListener(listener: EditListener): boolean {
  return editListeners.delete(listener);
}

// Message clicks. Phoenix reports a double click (desktop) on a message row as "rowDoubleTap";
// listeners get it as Equicord's click with `detail: 2`. While they run, a reply
// (CREATE_PENDING_REPLY) or MessageActions.startEditMessage presses the row's own Reply or Edit.
// Single clicks and the clicked element are not reported.
export type MessageClickListener = (message: unknown, channel: unknown, event: unknown) => void;

const clickListeners = new Set<MessageClickListener>();
let clickHook: (() => void) | null = null;

function clickEvent() {
  const target = {
    nodeType: 1,
    tagName: "DIV",
    parentElement: null,
    classList: { contains: () => false },
    closest: () => null,
    getAttribute: () => null,
    matches: () => false,
  };
  return {
    type: "click",
    detail: 2,
    button: 0,
    buttons: 0,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    target,
    currentTarget: target,
    defaultPrevented: false,
    preventDefault() {
      this.defaultPrevented = true;
    },
    stopPropagation() {},
  };
}

function onRowDoubleTap(ev: Phoenix.ViewEvent) {
  if (!ev.messageId || !ev.channelId || !clickListeners.size) return;
  noteContext({ channelId: ev.channelId, currentUserId: ev.currentUserId });
  // The cached copy may be newer than the row's, as Equicord's _handleClick prefers.
  const message =
    MessageStore.getMessage(ev.channelId, ev.messageId) ?? fromContext({ message: ev.message, messageId: ev.messageId, channelId: ev.channelId });
  const channel = channelOf(ev.channelId);
  duringRowPress(ev.press ?? null, () => {
    for (const listener of [...clickListeners]) {
      try {
        listener(message, channel, clickEvent());
      } catch (e) {
        phoenix.log.error("[MessageEvents] a click listener failed:", e instanceof Error ? `${e.name}: ${e.message}` : String(e));
      }
    }
  });
}

export function addClickListener(listener: MessageClickListener) {
  if (typeof listener !== "function") return listener;
  clickListeners.add(listener);
  if (!clickHook) {
    try {
      const off = phoenix.ui.onEvent("rowDoubleTap", (ev) => {
        onRowDoubleTap(ev);
      });
      clickHook = () => off();
    } catch (e) {
      phoenix.log.warn("[MessageEvents] message clicks are not reported here:", String(e));
    }
  }
  onCleanup(() => removeClickListener(listener));
  return listener;
}

export function removeClickListener(listener: MessageClickListener): boolean {
  const had = clickListeners.delete(listener);
  if (!clickListeners.size && clickHook) {
    const off = clickHook;
    clickHook = null;
    try {
      off();
    } catch { /* already gone */ }
  }
  return had;
}

// Current Equicord names for the same listeners.
export {
  addPreSendListener as addMessagePreSendListener,
  removePreSendListener as removeMessagePreSendListener,
  addPreEditListener as addMessagePreEditListener,
  removePreEditListener as removeMessagePreEditListener,
  addClickListener as addMessageClickListener,
  removeClickListener as removeMessageClickListener,
};

export default {
  addPreSendListener,
  removePreSendListener,
  addPreEditListener,
  removePreEditListener,
  addClickListener,
  removeClickListener,
};
