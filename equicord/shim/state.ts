// SPDX-License-Identifier: GPL-3.0-or-later
// Small shared mutable state the shims update as the user moves around the app.
// Phoenix has no store for "the open channel", so we track it from the UI contexts that
// carry a channelId (sends from the message box, commands, menus, message buttons).

export const state: { selectedChannelId: string | null; selectedGuildId: string | null } = {
  selectedChannelId: null,
  selectedGuildId: null,
};

export function noteChannel(channelId: string | null, guildId?: string | null) {
  // Another channel with no guild given: the old guild no longer holds.
  if (channelId && channelId !== state.selectedChannelId && guildId === undefined) state.selectedGuildId = null;
  if (channelId) state.selectedChannelId = channelId;
  if (guildId !== undefined) state.selectedGuildId = guildId;
}

/** The reply a message being sent answers, in the shape Discord's PendingReplyStore gives it. */
export interface PendingReply {
  channel: unknown;
  message: { id: string; channel_id: string; [k: string]: unknown };
  shouldMention: boolean;
  showMentionToggle: boolean;
}

/**
 * Thrown by a reply lookup (PendingReplyStore, the reply bar) made by a send listener before the
 * send's request has shown whether it is a reply. messageEvents catches it, holds the send and
 * runs the listener again once the request is made.
 */
export const NEED_REPLY: { readonly needReply: true } = Object.freeze({ needReply: true as const });

// The send whose listeners are running: its channel and, once known, its reply (null: none).
let sending: { channelId: string; known: boolean; reply: PendingReply | null } | null = null;

/** Runs `fn` as a send listener for `channelId`; `reply` is undefined while not yet known. */
export function duringSend<T>(channelId: string, reply: PendingReply | null | undefined, fn: () => T): T {
  const outer = sending;
  sending = { channelId, known: reply !== undefined, reply: reply ?? null };
  try {
    return fn();
  } finally {
    sending = outer;
  }
}

/**
 * The reply the message being sent to `channelId` (any channel when left out) answers. Outside a
 * send there is none: Phoenix can't read the chat bar.
 */
export function pendingReply(channelId?: string): PendingReply | null {
  if (!sending || (channelId && channelId !== sending.channelId)) return null;
  if (!sending.known) throw NEED_REPLY;
  return sending.reply;
}

// The message row a click listener is running for, and how to press its menu items.
let rowPress: ((action: string) => void) | null = null;

/** Runs `fn` as a message click listener on a row whose menu items `press` presses. */
export function duringRowPress<T>(press: ((action: string) => void) | null, fn: () => T): T {
  const outer = rowPress;
  rowPress = press;
  try {
    return fn();
  } finally {
    rowPress = outer;
  }
}

/**
 * Presses the clicked row's message menu item (`"message.actions.reply"`) while a click listener
 * runs. False outside one, where Phoenix can't reach a message row's menu.
 */
export function pressRowAction(action: string): boolean {
  if (!rowPress) return false;
  try {
    rowPress(action);
    return true;
  } catch (e) {
    phoenix.log.warn("[MessageEvents] could not press", action, String(e));
    return false;
  }
}
