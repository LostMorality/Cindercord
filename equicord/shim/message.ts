// SPDX-License-Identifier: GPL-3.0-or-later
// Discord's MessageRecord and UserRecord as Equicord plugins read them, built from the raw API
// message Phoenix hands over (a MessageContext's `message`, a gateway payload). The raw fields
// stay as they are (snake_case), and the client's camelCase views and helpers sit on top:
// `channel_id` and `getChannelId()`, `timestamp` as a Date-like with toDate(), embeds with
// `rawDescription`, `messageSnapshots`, `author` as a User with getAvatarURL().

type Raw = Record<string, unknown>;

export class User {
  [key: string]: unknown;
  id: string;
  username: string;
  globalName?: string | null;
  global_name?: string | null;
  discriminator: string;
  avatar?: string | null;
  bot: boolean;

  constructor(raw: Raw) {
    Object.assign(this, raw);
    this.id = String(raw.id ?? "");
    this.username = String(raw.username ?? "");
    this.discriminator = String(raw.discriminator ?? "0");
    this.globalName = (raw.global_name ?? raw.globalName ?? null) as string | null;
    this.global_name = this.globalName;
    this.avatar = (raw.avatar ?? null) as string | null;
    this.bot = raw.bot === true;
  }

  get tag() {
    return this.discriminator && this.discriminator !== "0" ? `${this.username}#${this.discriminator}` : this.username;
  }

  getAvatarURL(_guildId?: string, size = 128, canAnimate = false): string {
    if (!this.avatar) {
      const index = this.discriminator && this.discriminator !== "0" ? Number(this.discriminator) % 5 : Number((BigInt(this.id || "0") >> 22n) % 6n);
      return `https://cdn.discordapp.com/embed/avatars/${index}.png`;
    }
    const ext = canAnimate && this.avatar.startsWith("a_") ? "gif" : "webp";
    return `https://cdn.discordapp.com/avatars/${this.id}/${this.avatar}.${ext}?size=${size}`;
  }

  hasFlag(flag: number) {
    return ((Number(this.public_flags ?? this.flags ?? 0)) & flag) === flag;
  }

  isSystemUser() {
    return this.system === true;
  }

  // A bot account with no user behind it: webhook authors, which the API sends as bots with
  // discriminator "0000".
  isNonUserBot() {
    return this.bot && this.discriminator === "0000";
  }

  isVerifiedBot() {
    return this.bot && this.hasFlag(1 << 16);
  }

  isStaff() {
    return false;
  }

  toString() {
    return this.username;
  }
}

/** A User from a raw API user, or the value itself when it is one already. */
export function toUser(raw: unknown): User | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  return raw instanceof User ? raw : new User(raw as Raw);
}

class Timestamp {
  constructor(private readonly iso: string) {}
  toDate() {
    return new Date(this.iso);
  }
  valueOf() {
    return Date.parse(this.iso);
  }
  unix() {
    return Math.floor(Date.parse(this.iso) / 1000);
  }
  toISOString() {
    return new Date(this.iso).toISOString();
  }
  toString() {
    return this.iso;
  }
  toJSON() {
    return this.iso;
  }
}

function toEmbed(raw: Raw): Raw {
  const fields = Array.isArray(raw.fields) ? raw.fields : [];
  return {
    ...raw,
    rawTitle: raw.title,
    rawDescription: raw.description,
    fields: fields.map((f: Raw) => ({ ...f, rawName: f.name, rawValue: f.value })),
  };
}

export interface MessageModel extends Raw {
  id: string;
  channel_id: string;
  content: string;
  author: User;
  embeds: Raw[];
  attachments: Raw[];
  getChannelId(): string;
}

// Who "you" are and your roles in a guild, set by stores.ts (which imports this file).
let me: { id(): string | undefined; roles(guildId: string): string[] } = { id: () => undefined, roles: () => [] };
export function setMentionSource(src: typeof me) {
  me = src;
}

/** Discord's `mentioned`: @everyone/@here, you by name, or one of your roles. */
function mentionsMe(r: Raw, mentions: string[], guildId: unknown): boolean {
  if (r.mention_everyone === true) return true;
  const id = me.id();
  if (!id) return false;
  if (mentions.includes(id)) return true;
  const roles = Array.isArray(r.mention_roles) ? (r.mention_roles as unknown[]).map(String) : [];
  if (!roles.length || typeof guildId !== "string") return false;
  const mine = me.roles(guildId);
  return roles.some((x) => mine.includes(x));
}

/** The client's message record over a raw API message. */
export function toMessage(raw: unknown, fallback?: { id?: string; channelId?: string | null }): MessageModel {
  const r = (raw && typeof raw === "object" ? raw : {}) as Raw;
  if ((r as { __phx?: boolean }).__phx) return r as MessageModel;
  const id = String(r.id ?? fallback?.id ?? "");
  const channelId = String(r.channel_id ?? r.channelId ?? fallback?.channelId ?? "");
  const author = toUser(r.author) ?? new User({ id: "0", username: "Unknown" });
  const snapshots = Array.isArray(r.message_snapshots) ? r.message_snapshots : [];
  const mentions = Array.isArray(r.mentions) ? r.mentions : [];
  const flags = Number(r.flags ?? 0);
  const mentionIds = mentions.map((u: unknown) => (u && typeof u === "object" ? String((u as Raw).id) : String(u)));
  const m: MessageModel = {
    ...r,
    __phx: true,
    id,
    channel_id: channelId,
    content: typeof r.content === "string" ? r.content : "",
    author,
    embeds: (Array.isArray(r.embeds) ? r.embeds : []).map((e: Raw) => toEmbed(e)),
    attachments: Array.isArray(r.attachments) ? r.attachments : [],
    mentions: mentionIds,
    mentioned: mentionsMe(r, mentionIds, r.guild_id),
    mentionRoles: r.mention_roles ?? [],
    mentionEveryone: r.mention_everyone === true,
    messageReference: r.message_reference,
    messageSnapshots: snapshots.map((s: Raw) => ({ ...s, message: toMessage(s.message ?? {}, { channelId }) })),
    stickerItems: Array.isArray(r.sticker_items) ? r.sticker_items : [],
    // Discord's message record always carries these as arrays, and plugins read .length on them.
    components: Array.isArray(r.components) ? r.components : [],
    reactions: Array.isArray(r.reactions) ? r.reactions : [],
    codedLinks: Array.isArray(r.codedLinks) ? r.codedLinks : [],
    giftCodes: Array.isArray(r.giftCodes) ? r.giftCodes : [],
    mentionChannels: Array.isArray(r.mention_channels) ? r.mention_channels : [],
    pinned: r.pinned === true,
    tts: r.tts === true,
    editedTimestamp: r.edited_timestamp ? new Timestamp(String(r.edited_timestamp)) : null,
    timestamp: new Timestamp(typeof r.timestamp === "string" ? r.timestamp : new Date().toISOString()),
    type: Number(r.type ?? 0),
    flags,
    state: "SENT",
    getChannelId: () => channelId,
    hasFlag: (flag: number) => (flags & flag) === flag,
    isEdited: () => !!r.edited_timestamp,
    isSystemDM: () => false,
    isFirstMessageInForumPost: () => false,
    isPoll: () => !!r.poll,
    toJS: () => r,
  } as MessageModel;
  return m;
}

/** The message a Phoenix MessageContext is about, as the client's record. */
export function fromContext(ctx: { messageId?: string; channelId?: string | null; message?: unknown } | undefined): MessageModel {
  return toMessage(ctx?.message, { id: ctx?.messageId, channelId: ctx?.channelId ?? undefined });
}

/** A made-up message for probing what a menu or popover would show. */
export function sampleMessage(channelId: string, embedded = false): MessageModel {
  return toMessage({
    id: "1000000000000000001",
    channel_id: channelId,
    content: "Sample: 5 km, 10 lbs, 72°F, 3 inches, aGVsbG8gd29ybGQ= https://example.com/page",
    author: { id: "1000000000000000002", username: "sample", discriminator: "0" },
    embeds: embedded ? [{ type: "link", url: "https://example.com/page", title: "Example" }] : [],
    attachments: [],
    mentions: [],
    timestamp: new Date().toISOString(),
    type: 0,
    flags: 0,
  });
}
