// SPDX-License-Identifier: GPL-3.0-or-later
// Discord modules Equicord plugins look up with @webpack finders, that Phoenix can stand in
// for. webpack.js asks here before handing out the catch-all stub. Keyed by what the plugin
// searches for: props (findByProps) or a code fragment (findByCode).

import { markLocalMessage } from "./flux";
import { restRequest } from "./rest";
import { UserStore } from "./stores";

type Raw = Record<string, unknown>;

let localSeq = 0;
/** Discord's createBotMessage: a local message from Clyde, shown when dispatched. */
export function createBotMessage(o: { channelId: string; content?: string; embeds?: unknown[]; loggingName?: string }): Raw {
  const id = `${BigInt(Date.now() - 1420070400000) << 22n | BigInt(++localSeq & 0xfff)}`;
  markLocalMessage(id);
  return {
    id,
    type: 0,
    flags: 64,
    content: String(o?.content ?? ""),
    channel_id: String(o?.channelId ?? ""),
    author: { id: "1", username: "Clyde", discriminator: "0000", bot: true, avatar: null, global_name: "Clyde" },
    attachments: [],
    embeds: Array.isArray(o?.embeds) ? o.embeds : [],
    mentions: [],
    mention_roles: [],
    mention_everyone: false,
    pinned: false,
    tts: false,
    timestamp: new Date().toISOString(),
    edited_timestamp: null,
    state: "SENT",
  };
}

// Friend invites (FriendInvites): /users/@me/invites. Like Discord's own actions, each one
// rejects when the request fails, so a command reports the error instead of claiming success.
const friendInvites = {
  async createFriendInvite() {
    const r = await restRequest("post", { url: "/users/@me/invites", body: {} });
    if (!r.ok) throw new Error(`Discord refused the invite (${r.status})`);
    return r.body;
  },
  async getAllFriendInvites() {
    const r = await restRequest("get", { url: "/users/@me/invites" });
    if (!r.ok) throw new Error(`Couldn't read your friend invites (${r.status})`);
    return Array.isArray(r.body) ? r.body : [];
  },
  async revokeFriendInvites() {
    const r = await restRequest("delete", { url: "/users/@me/invites" });
    if (!r.ok) throw new Error(`Couldn't revoke your friend invites (${r.status})`);
    return r.body;
  },
};

// The embed converter ShowMessageEmbeds passes unfurled embeds through: the API shape is what
// Phoenix shows, so it returns the embed as given. Discord calls it as
// convert(channelId, messageId, embed).
const embedFromApi = (_channelId: unknown, _messageId: unknown, embed: unknown) => embed;

const BY_PROPS: Array<{ props: string[]; value: unknown }> = [
  { props: ["createFriendInvite"], value: friendInvites },
  { props: ["getAllFriendInvites"], value: friendInvites },
  { props: ["revokeFriendInvites"], value: friendInvites },
  { props: ["getCurrentUser", "getUser"], value: UserStore },
];

const BY_CODE: Array<{ code: string; value: unknown }> = [
  { code: 'username:"Clyde"', value: createBotMessage },
  { code: '.uniqueId("embed_")', value: embedFromApi },
  { code: "uniqueId(\"embed_\")", value: embedFromApi },
];

export function knownByProps(props: unknown[]): unknown {
  const want = props.filter((p): p is string => typeof p === "string");
  if (!want.length) return undefined;
  return BY_PROPS.find((k) => want.every((p) => k.props.includes(p)))?.value;
}

export function knownByCode(code: unknown[]): unknown {
  const want = code.filter((c): c is string => typeof c === "string");
  return BY_CODE.find((k) => want.some((c) => c.includes(k.code)))?.value;
}
