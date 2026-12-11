// SPDX-License-Identifier: GPL-3.0-or-later
// @utils/discord and @api/MessageUpdater on Phoenix (PORT-PLAN 2.1 #6, #8, #14):
//   sendMessage           -> MessageActions.sendMessage (Discord's REST API, options mapped)
//   copyWithToast         -> phoenix.ui.copy + toast
//   insertTextIntoChatInputBox -> copy + toast (Phoenix can't type into the message box)
//   openImageModal / openPrivateChannel / openUserProfile / openInviteModal -> phoenix.ui.openUrl
//   updateMessage         -> phoenix.messages.updateLocal (what this device shows), then the
//                            message's accessories are drawn again

import { MessageActions, restRequest } from "./rest";
import { ChannelStore, GuildStore, SelectedChannelStore, SelectedGuildStore, UserStore } from "./stores";
import { warnOnce } from "./render";
import { redrawMessage } from "./ui";

type Raw = Record<string, unknown>;

export function getIntlMessage(key: string, _values?: Record<PropertyKey, unknown>): string {
  return String(key ?? "");
}
export function getIntlMessageFromHash(hashedKey: string, _values?: Record<PropertyKey, unknown>, originalKey?: string): string {
  return String(originalKey ?? hashedKey ?? "");
}

export function getCurrentChannel() {
  const id = SelectedChannelStore.getChannelId();
  return id ? ChannelStore.getChannel(id) : undefined;
}
export function getCurrentGuild() {
  const id = SelectedGuildStore.getGuildId();
  return id ? GuildStore.getGuild(id) : undefined;
}

export const enum Theme {
  Dark = 1,
  Light = 2,
}
export function getTheme(): Theme {
  return Theme.Dark;
}

export function openUrl(url: string): boolean {
  const open = (phoenix.ui as { openUrl?: (u: string) => void }).openUrl;
  if (typeof open !== "function") {
    warnOnce("opening links needs Desktop Phoenix");
    return false;
  }
  try {
    open(String(url));
    return true;
  } catch (e) {
    phoenix.log.warn("[links] could not open", String(e));
    return false;
  }
}

/** A path inside Discord ("/channels/@me/123") as a discord:// link. */
export function openDiscordPath(path: string): boolean {
  const p = String(path ?? "");
  if (!p.startsWith("/")) return false;
  return openUrl(`discord://-${p}`);
}

export function openPrivateChannel(userId: string, navigateToChannel = true) {
  const dm = ChannelStore.getDMFromUserId(userId);
  if (dm && navigateToChannel) {
    openDiscordPath(`/channels/@me/${dm}`);
    return;
  }
  void restRequest("post", { url: "/users/@me/channels", body: { recipients: [userId] } }).then((r) => {
    const id = (r.body as Raw | undefined)?.id;
    if (r.ok && typeof id === "string" && navigateToChannel) openDiscordPath(`/channels/@me/${id}`);
  });
}

export async function openUserProfile(id: string) {
  openDiscordPath(`/users/${id}`);
}

export async function openInviteModal(code: string) {
  return openUrl(`https://discord.gg/${encodeURIComponent(String(code))}`);
}

export function insertTextIntoChatInputBox(text: string) {
  try {
    phoenix.ui.copy(String(text));
    phoenix.ui.toast("Copied. Paste it into the message box.");
  } catch (e) {
    phoenix.log.warn("[discord] could not copy:", String(e));
  }
}

export async function copyWithToast(text: string, toastMessage = "Copied to clipboard!") {
  try {
    phoenix.ui.copy(String(text));
    phoenix.ui.toast(toastMessage);
  } catch (e) {
    phoenix.log.warn("[discord] could not copy:", String(e));
  }
}

export interface MessageOptions {
  messageReference?: Raw;
  allowedMentions?: Raw;
  stickerIds?: string[];
  attachmentsToUpload?: unknown[];
  poll?: Raw;
}

export function sendMessage(channelId: string, data: Raw, waitForChannelReady = true, options: MessageOptions = {}) {
  const messageData = { content: "", invalidEmojis: [], tts: false, validNonShortcutEmojis: [], ...(data ?? {}) };
  return MessageActions.sendMessage(channelId, messageData as { content: string }, waitForChannelReady, options);
}

export function openImageModal(item: { url?: string; original?: string }) {
  const url = item?.original ?? item?.url;
  if (typeof url === "string") openUrl(url);
}
export const openMediaModal = (opts: { items?: Array<{ url?: string; original?: string }> }) => openImageModal(opts?.items?.[0] ?? {});

export async function fetchUserProfile(id: string, options?: Raw, _cache = true) {
  const r = await restRequest("get", { url: `/users/${id}/profile`, query: { with_mutual_guilds: false, with_mutual_friends_count: false, ...(options ?? {}) } });
  return r.ok ? (r.body as Raw) : undefined;
}

export function getUniqueUsername(user: { discriminator?: string; username?: string; tag?: string }) {
  return !user?.discriminator || user.discriminator === "0" ? String(user?.username ?? "") : String(user.tag ?? `${user.username}#${user.discriminator}`);
}

export function getGuildAcronym(guild: { name?: string }) {
  return String(guild?.name ?? "")
    .replace(/'s /g, " ")
    .replace(/\w+/g, (w) => w[0])
    .replace(/\s/g, "");
}

export function hasGuildFeature(guild: { features?: Iterable<string> }, feature: string) {
  const f = guild?.features;
  if (!f) return false;
  return f instanceof Set ? f.has(feature) : [...f].includes(feature);
}

export async function confirmAction(o: { title?: string; subtitle?: string; confirmText?: string; cancelText?: string; onConfirm?: () => void; onCancel?: () => void }) {
  const i = await phoenix.ui.choose({
    title: o?.title ?? "Are you sure?",
    message: o?.subtitle ?? " ",
    options: [o?.confirmText ?? "Confirm", o?.cancelText ?? "Cancel"],
  });
  if (i === 0) o?.onConfirm?.();
  else o?.onCancel?.();
  return i === 0;
}

export function getCurrentUser() {
  return UserStore.getCurrentUser();
}

// MessageUpdater: the client's record fields back to API fields.
function embedToRaw(e: Raw): Raw {
  const { rawTitle, rawDescription, fields, ...rest } = e;
  return {
    ...rest,
    ...(rawTitle !== undefined ? { title: rawTitle } : {}),
    ...(rawDescription !== undefined ? { description: rawDescription } : {}),
    ...(Array.isArray(fields)
      ? { fields: fields.map((f: Raw) => ({ name: f.rawName ?? f.name, value: f.rawValue ?? f.value, inline: f.inline })) }
      : {}),
  };
}

export function updateMessage(channelId: string, messageId: string, fields?: Raw) {
  const update = phoenix.messages?.updateLocal;
  if (typeof update !== "function") return;
  const patch: Raw = { id: messageId, channel_id: channelId };
  for (const [k, v] of Object.entries(fields ?? {})) {
    if (k === "embeds" && Array.isArray(v)) patch.embeds = v.map((e) => embedToRaw(e as Raw));
    else if (k === "editedTimestamp") patch.edited_timestamp = v ? String(v) : null;
    else if (k === "messageReference") patch.message_reference = v;
    else if (k === "stickerItems") patch.sticker_items = v;
    else if (k === "mentionEveryone") patch.mention_everyone = v;
    else if (typeof v !== "function") patch[k] = v;
  }
  try {
    update(patch as never);
  } catch (e) {
    phoenix.log.warn("[messages] could not update a message:", String(e));
  }
  // Equicord's updateMessage also draws the message again, so accessories read the new state.
  redrawMessage(messageId);
}

