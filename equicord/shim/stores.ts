// SPDX-License-Identifier: GPL-3.0-or-later
// Discord flux stores, backed by Phoenix's SQLite cache (phoenix.stores.sql, async/read-only)
// and warmed live from gateway events. Equicord code calls these synchronously, so getters
// read in-memory caches; anything not yet cached returns undefined. Call warm() at startup.
//
// NOTE (partial): the cache.sqlite schema is only partly known (study open question), so SQL
// lookups are best-effort. Live caching from messageCreate covers the common case (authors and
// channels you can see). Plugins that need a full member/guild graph are rated Medium/Hard.

import { FluxDispatcher, FluxStore, gatewayFor, rawType, seedVoiceChannel, setVoiceSource } from "./flux";
import { noteChannel, pendingReply, state } from "./state";
import { setMentionSource, toMessage, toUser, type User as UserRecord } from "./message";

type User = Record<string, unknown> & { id: string; username?: string };
type Raw = Record<string, unknown>;

// Channel types, per resources/channel#channel-object-channel-types.
const DM = 1;
const GROUP_DM = 3;
const THREADS = new Set([10, 11, 12]);

// Discord's ChannelRecord as plugins use it: the raw fields plus the type checks, with
// `recipients` as user ids (the client keeps the user objects in `rawRecipients`).
export class Channel {
  [key: string]: unknown;
  id: string;
  type?: number;
  guild_id?: string;
  name?: string;
  recipients: string[] = [];
  rawRecipients: User[] = [];

  constructor(id: string) {
    this.id = id;
  }

  isDM() {
    return this.type === DM;
  }
  isGroupDM() {
    return this.type === GROUP_DM;
  }
  isMultiUserDM() {
    return this.type === GROUP_DM;
  }
  isPrivate() {
    return this.type === DM || this.type === GROUP_DM;
  }
  isSystemDM() {
    return this.type === DM && this.rawRecipients.some((u) => u.system === true);
  }
  isThread() {
    return this.type !== undefined && THREADS.has(this.type);
  }
  isAnnouncementThread() {
    return this.type === 10;
  }
  isCategory() {
    return this.type === 4;
  }
  isGuildVoice() {
    return this.type === 2;
  }
  isGuildStageVoice() {
    return this.type === 13;
  }
  isGuildVocal() {
    return this.type === 2 || this.type === 13;
  }
  isVocal() {
    return this.type === 2 || this.type === 13 || this.type === DM || this.type === GROUP_DM;
  }
  isDirectory() {
    return this.type === 14;
  }
  isForumChannel() {
    return this.type === 15;
  }
  isMediaChannel() {
    return this.type === 16;
  }
  isForumLikeChannel() {
    return this.type === 15 || this.type === 16;
  }
  isNSFW() {
    return this.nsfw === true;
  }
  isOwner(userId: string) {
    return this.owner_id === userId;
  }
  isArchivedThread() {
    return this.isThread() && (this.thread_metadata as Raw | undefined)?.archived === true;
  }
  // A thread in a forum or media channel. Discord keeps the parent's type on the record; here
  // the parent comes from the cache, so a post whose forum isn't cached reads as a plain thread.
  isForumPost() {
    if (this.type !== 11 || typeof this.parent_id !== "string") return false;
    return channels.get(this.parent_id)?.isForumLikeChannel() === true;
  }
  hasFlag(flag: number) {
    return (Number(this.flags ?? 0) & flag) === flag;
  }
  getApplicationId() {
    return typeof this.application_id === "string" ? this.application_id : undefined;
  }
  getDefaultLayout() {
    return Number(this.default_forum_layout ?? 0);
  }
  getDefaultSortOrder() {
    return Number(this.default_sort_order ?? 0);
  }
  getGuildId() {
    return this.guild_id ?? null;
  }
  // Not on Discord's ChannelRecord, but PingNotifications calls it and throws there on every
  // message; here it answers from the same mute settings UserGuildSettingsStore reads (a DM's
  // mute is a channel override in the settings with no guild).
  isMuted() {
    const guildId = this.guild_id ?? null;
    return UserGuildSettingsStore.isChannelMuted(guildId, this.id) || UserGuildSettingsStore.isCategoryMuted(guildId, this.id);
  }
  getRecipientId() {
    return this.type === DM ? this.recipients[0] : undefined;
  }
  toString() {
    return this.name ?? this.id;
  }
}

const users = new Map<string, User>();
// Every Equicord bundle keeps its own copy of these caches in the one shared plugin heap, so
// they are capped: the oldest entries go first (your own entry is kept).
const MAX_USERS = 5000;
const MAX_PRESENCES = 5000;
const MAX_MEMBERS_PER_GUILD = 2000;
const MAX_MEMBER_GUILDS = 200;
const MAX_MESSAGE_CHANNELS = 50;
function put<V>(map: Map<string, V>, key: string, value: V, max: number) {
  map.delete(key);
  map.set(key, value);
  if (map.size <= max) return;
  const me = currentUser?.id;
  for (const k of map.keys()) {
    if (map.size <= max) break;
    if (k !== me && k !== key) map.delete(k);
  }
}
const channels = new Map<string, Channel>();
const fetchedChannels = new Set<string>(); // private channels already asked for once
const guilds = new Map<string, Record<string, unknown> & { id: string }>();
let currentUser: User | undefined;
let warmed = false;
let fetching = false;

const RETRIES = 8; // tries per round, 2 s apart and doubling (about 8 min in all)
const DENIED_WAIT = 10 * 60_000; // after a 401/403 (token revoked, account locked)
const ROUND_WAIT = 60_000; // after a round that ran out without an answer
let nextRound = 0; // Date.now() before which getCurrentUser() starts no new round

// The current user. Plugins load at app start, before Discord made the request that gives
// pu its session, so the first tries fail with "no session": keep trying (with phoenix.sleep)
// instead of giving up for the whole session. getCurrentUser() starts a new round when the
// last one ran out.
async function fetchMe() {
  if (currentUser || fetching) return;
  fetching = true;
  try {
    for (let attempt = 0; attempt < RETRIES && !currentUser; attempt++) {
      try {
        const me = await phoenix.discord.get("/users/@me");
        if (me.ok) {
          currentUser = me.json<User>();
          if (currentUser?.id) put(users, currentUser.id, currentUser, MAX_USERS);
          return;
        }
        // Asking again with a refused token only earns the IP a Cloudflare ban.
        if (me.status === 401 || me.status === 403) {
          nextRound = Date.now() + DENIED_WAIT;
          return;
        }
      } catch (e) {
        // Built without discord-read: asking again cannot help.
        if (/@permissions/.test(String(e))) {
          nextRound = Number.POSITIVE_INFINITY;
          return;
        }
        if (attempt === 0) phoenix.log.info("[stores] current user not available yet, retrying:", String(e));
      }
      const sleep = (phoenix as unknown as { sleep?: (ms: number) => Promise<void> }).sleep;
      if (typeof sleep !== "function") break;
      await sleep(Math.min(60000, 2000 * 2 ** attempt));
    }
    if (!currentUser) nextRound = Date.now() + ROUND_WAIT;
  } finally {
    fetching = false;
  }
}

function channelFor(id: string): Channel {
  let channel = channels.get(id);
  if (!channel) channels.set(id, (channel = new Channel(id)));
  return channel;
}

function addRecipient(channel: Channel, user: User) {
  if (!user?.id || channel.recipients.includes(user.id)) return;
  channel.recipients.push(user.id);
  channel.rawRecipients.push(user);
}

// A channel object from the API, READY or GUILD_CREATE. Recipients come as user objects, or in
// READY as `recipient_ids` (the users themselves are in READY's user list).
function mergeChannel(raw: Raw, guildId?: string): Channel | undefined {
  if (typeof raw.id !== "string") return undefined;
  const channel = channelFor(raw.id);
  const { recipients, recipient_ids: recipientIds, ...fields } = raw;
  Object.assign(channel, fields);
  if (guildId && !channel.guild_id) channel.guild_id = guildId;
  const list = Array.isArray(recipients)
    ? (recipients as User[])
    : Array.isArray(recipientIds)
      ? recipientIds.map((id) => users.get(String(id)) ?? ({ id: String(id) } as User))
      : undefined;
  if (list) {
    channel.recipients = [];
    channel.rawRecipients = [];
    for (const u of list) {
      if (!u?.id) continue;
      put(users, u.id, { ...users.get(u.id), ...u }, MAX_USERS);
      addRecipient(channel, u);
    }
  }
  return channel;
}

// Messages name the channel type but not who else is in a DM, so a private channel is asked
// for once per session to fill in its recipients and name.
async function fetchPrivateChannel(id: string) {
  if (fetchedChannels.has(id)) return;
  fetchedChannels.add(id);
  try {
    const res = await phoenix.discord.get(`/channels/${id}`);
    if (res.ok) mergeChannel(res.json<Raw>());
    else if (res.status !== 401 && res.status !== 403 && res.status !== 404) fetchedChannels.delete(id);
  } catch (e) {
    // Built without discord-read: asking again cannot help.
    if (/@permissions/.test(String(e))) return;
    fetchedChannels.delete(id);
    phoenix.log.info("[stores] channel", id, "not available yet:", String(e));
  }
}

function cacheMessage(m: Raw) {
  const author = m.author as User | undefined;
  if (author?.id) put(users, author.id, { ...users.get(author.id), ...author }, MAX_USERS);
  if (typeof m.channel_id !== "string") return;
  const channel = channelFor(m.channel_id);
  if (typeof m.guild_id === "string") channel.guild_id = m.guild_id;
  if (typeof m.channel_type === "number") channel.type = m.channel_type;
  if (!channel.isPrivate()) return;
  // The other side of a DM is whoever wrote the message, unless that was us.
  const me = currentUser?.id;
  if (author?.id && me && author.id !== me && (channel.type === GROUP_DM || channel.recipients.length === 0)) {
    addRecipient(channel, users.get(author.id) ?? author);
  }
  if (!fetchedChannels.has(channel.id)) void fetchPrivateChannel(channel.id);
}

// Busy events (every presence change, member chunks) are only followed once a plugin asks a
// store that needs them, so a plugin that never looks pays nothing for them.
const lazyWired = new Set<string>();
function need(what: "presences" | "members") {
  if (!warmed || lazyWired.has(what)) return;
  lazyWired.add(what);
  const sub = (type: string, fn: (a: Raw) => void) =>
    FluxDispatcher.subscribe(type, (a) => {
      try {
        fn(a as Raw);
      } catch (e) {
        phoenix.log.warn(`[stores] ${type} not cached:`, String(e));
      }
    });
  if (what === "presences") sub("PRESENCE_UPDATE", (a) => notePresence(a));
  else {
    sub("GUILD_MEMBERS_CHUNK", (a) => {
      if (typeof a.guild_id !== "string" || !Array.isArray(a.members)) return;
      for (const m of a.members) if (m && typeof m === "object") noteMember(a.guild_id, m as Raw);
    });
    sub("GUILD_MEMBER_UPDATE", (a) => {
      if (typeof a.guild_id === "string") noteMember(a.guild_id, a);
    });
  }
}

export async function warm() {
  if (warmed) return;
  warmed = true;
  // Live-cache authors and channels from incoming messages and joined guilds. These subscribe
  // before any plugin's start() does, so a plugin's MESSAGE_CREATE handler sees the channel.
  // A cache feed this build's gateway lacks is skipped quietly; the cache just stays as READY left it.
  const on = (type: string, fn: (a: Raw) => void) =>
    gatewayFor(type) &&
    FluxDispatcher.subscribe(type, (a) => {
      try {
        fn(a as Raw);
      } catch (e) {
        phoenix.log.warn(`[stores] ${type} not cached:`, String(e));
      }
    });
  on("MESSAGE_CREATE", (a) => {
    const m = a.message as Raw | undefined;
    if (!m || typeof m !== "object") return;
    cacheMessage(m);
    rememberMessage(m);
    if (m.member && typeof m.member === "object" && typeof m.guild_id === "string") noteMember(m.guild_id, m.member as Raw, m.author as Raw);
  });
  on("MESSAGE_UPDATE", (a) => {
    const m = a.message as Raw | undefined;
    if (m && typeof m === "object" && typeof m.channel_id === "string" && messages.get(m.channel_id)?.has(String(m.id))) rememberMessage(m);
  });
  on("MESSAGE_DELETE", (a) => {
    if (typeof a.channelId === "string") messages.get(a.channelId)?.delete(String(a.id));
  });
  on("MESSAGE_DELETE_BULK", (a) => {
    const cached = typeof a.channelId === "string" ? messages.get(a.channelId) : undefined;
    if (cached && Array.isArray(a.ids)) for (const id of a.ids) cached.delete(String(id));
  });
  on("GUILD_CREATE", (a) => noteGuild(a));
  on("GUILD_EMOJIS_UPDATE", (a) => {
    if (typeof a.guild_id === "string" && Array.isArray(a.emojis)) guildEmojis.set(a.guild_id, a.emojis as Raw[]);
  });
  on("VOICE_STATE_UPDATE", (a) => {
    // Where the user was, for a VOICE_STATE_UPDATES subscriber that runs after this.
    const userId = String(a.user_id ?? "");
    seedVoiceChannel(userId, voiceStates.get(userId)?.channelId ?? null);
    noteVoice(a);
  });
  on("SESSIONS_REPLACE", (a) => noteSessions(Array.isArray(a) ? a : (a as Raw).sessions ?? Object.values(a).filter((v) => v && typeof v === "object")));
  // The action's `type` is the event name; the relationship's own type was kept aside.
  on("RELATIONSHIP_ADD", (a) => noteRelationship({ ...a, type: rawType(a as never) ?? a.type }));
  on("RELATIONSHIP_REMOVE", (a) => void relationships.delete(String(a.id ?? "")));
  on("USER_GUILD_SETTINGS_UPDATE", (a) => noteGuildSettings(a));
  on("CONNECTION_OPEN", (a) => {
    const user = a.user as User | undefined;
    if (user?.id) {
      currentUser = { ...currentUser, ...user };
      put(users, user.id, currentUser, MAX_USERS);
    }
    // Users first: READY's DM channels name their recipients by id, from this list.
    if (Array.isArray(a.users)) for (const u of a.users as User[]) if (u?.id) put(users, u.id, { ...users.get(u.id), ...u }, MAX_USERS);
    if (Array.isArray(a.relationships)) for (const r of a.relationships) if (r && typeof r === "object") noteRelationship(r as Raw);
    if (Array.isArray(a.private_channels)) for (const c of a.private_channels) if (c && typeof c === "object") mergeChannel(c as Raw);
    // The guilds you are in, with their channels, emojis and voice states: most never send a
    // GUILD_CREATE later. merged_members lines up with them (your own member in each).
    const merged = Array.isArray(a.merged_members) ? (a.merged_members as unknown[]) : [];
    if (Array.isArray(a.guilds)) {
      a.guilds.forEach((g, i) => {
        if (!g || typeof g !== "object") return;
        noteGuild(g as Raw);
        const id = (g as Raw).id;
        const mine = merged[i];
        if (typeof id === "string" && Array.isArray(mine)) for (const m of mine) if (m && typeof m === "object") noteMember(id, m as Raw);
      });
    }
    const ugs = a.user_guild_settings as Raw | Raw[] | undefined;
    const ugsList = Array.isArray(ugs) ? ugs : Array.isArray(ugs?.entries) ? (ugs!.entries as Raw[]) : [];
    for (const s of ugsList) if (s && typeof s === "object") noteGuildSettings(s);
    if (Array.isArray(a.sessions)) noteSessions(a.sessions);
  });
  await fetchMe();
}

// A guild from READY or GUILD_CREATE: its fields (READY keeps them under `properties`), and
// its channels, members, voice states, presences and emojis into their stores.
function noteGuild(g: Raw) {
  if (typeof g.id !== "string") return;
  const { channels: chans, members: mems, voice_states: voices, presences: pres, emojis, threads: _t, ...fields } = g;
  guilds.set(g.id, { ...guilds.get(g.id), ...((fields.properties as Raw | undefined) ?? {}), ...fields, id: g.id });
  if (Array.isArray(chans)) for (const c of chans) if (c && typeof c === "object") mergeChannel(c as Raw, g.id);
  if (Array.isArray(mems)) for (const m of mems) if (m && typeof m === "object") noteMember(g.id, m as Raw);
  if (Array.isArray(voices)) for (const v of voices) if (v && typeof v === "object") noteVoice(v as Raw, g.id);
  if (Array.isArray(pres)) for (const p of pres) if (p && typeof p === "object") notePresence(p as Raw);
  if (Array.isArray(emojis)) guildEmojis.set(g.id, emojis as Raw[]);
}

// Discord's stores hand out UserRecords (getAvatarURL(), isNonUserBot(), ...). The cache keeps
// plain API users and replaces an entry when it changes, so each one gets its record once.
const records = new WeakMap<object, UserRecord>();
function record(raw: User | undefined): UserRecord | undefined {
  if (!raw) return undefined;
  let r = records.get(raw);
  if (!r) records.set(raw, (r = toUser(raw)!));
  return r;
}

// The signed-in user's id from the last UI context (every one carries it), for while
// /users/@me has not answered: the id is enough for "is this mine" checks.
let contextUserId: string | undefined;
let contextStub: User | undefined;

/** What a UI context says about where the user is and who they are. */
export function noteContext(ctx: { channelId?: string | null; currentUserId?: string | null } | null | undefined) {
  if (ctx?.channelId) noteChannel(ctx.channelId);
  if (typeof ctx?.currentUserId === "string" && ctx.currentUserId) contextUserId = ctx.currentUserId;
}

export const UserStore = Object.assign(new FluxStore(), {
  getUser: (id: string) => record(users.get(id)),
  getCurrentUser: () => {
    // Only in a plugin that warmed the stores (not in the builder's dry run).
    if (!currentUser && warmed && Date.now() >= nextRound) void fetchMe();
    if (currentUser) return record(currentUser);
    if (!contextUserId) return undefined;
    const known = users.get(contextUserId);
    if (known) return record(known);
    if (contextStub?.id !== contextUserId) contextStub = { id: contextUserId };
    return record(contextStub);
  },
  getUsers: () => Object.fromEntries([...users].map(([id, u]) => [id, record(u)])),
  forEach: (fn: (u: UserRecord) => void) => users.forEach((u) => fn(record(u)!)),
});

export const ChannelStore = Object.assign(new FluxStore(), {
  getChannel: (id: string) => channels.get(id),
  getBasicChannel: (id: string) => channels.get(id),
  // Discord returns the DM's channel id, not the channel.
  getDMFromUserId: (userId: string) => {
    for (const c of channels.values()) if (c.isDM() && c.recipients[0] === userId) return c.id;
    return undefined;
  },
  getDMUserIds: () => [...channels.values()].filter((c) => c.isDM() && c.recipients[0]).map((c) => c.recipients[0]),
  getMutablePrivateChannels: () =>
    Object.fromEntries([...channels.values()].filter((c) => c.isPrivate()).map((c) => [c.id, c])),
  hasChannel: (id: string) => channels.has(id),
});

/**
 * The channel a UI surface is about, as Discord always has it: the cached record, or one with
 * just the id (and the guild, when the caller knows it) while the cache hasn't seen it.
 */
export function channelOf(id: string | null | undefined, guildId?: string | null): Channel {
  const known = id ? channels.get(id) : undefined;
  if (known) return known;
  const stub = new Channel(id || "0");
  if (guildId) stub.guild_id = guildId;
  return stub;
}

export const GuildStore = Object.assign(new FluxStore(), {
  getGuild: (id: string) => guilds.get(id),
  getGuilds: () => Object.fromEntries(guilds),
  getGuildCount: () => guilds.size,
});

export const SelectedChannelStore = Object.assign(new FluxStore(), {
  getChannelId: () => state.selectedChannelId ?? undefined,
  getLastSelectedChannelId: () => state.selectedChannelId ?? undefined,
  getCurrentlySelectedChannelId: () => state.selectedChannelId ?? undefined,
  getVoiceChannelId: () => (currentUser ? voiceStates.get(currentUser.id)?.channelId ?? null : null),
});

// The open channel's guild, or null in a DM or where no guild is known, as Discord answers.
function selectedGuildId(): string | null {
  const id = state.selectedChannelId;
  const channel = id ? channels.get(id) : undefined;
  if (channel?.guild_id) return channel.guild_id;
  if (channel?.isPrivate()) return null;
  return state.selectedGuildId ?? null;
}

export const SelectedGuildStore = Object.assign(new FluxStore(), {
  getGuildId: selectedGuildId,
  getLastSelectedGuildId: selectedGuildId,
});

// Relationships from READY (and the REST list once, when a plugin asks before READY was seen).
const relationships = new Map<string, { type: number; nickname?: string | null }>();
let relationshipsAsked = false;
function askRelationships() {
  if (relationshipsAsked || relationships.size || !warmed) return;
  relationshipsAsked = true;
  void phoenix.discord
    .get("/users/@me/relationships")
    .then((r) => {
      if (!r.ok) return;
      for (const rel of r.json<Raw[]>() ?? []) noteRelationship(rel);
    })
    .catch(() => {});
}
function noteRelationship(rel: Raw) {
  const id = String(rel.id ?? (rel.user as Raw | undefined)?.id ?? "");
  if (!id) return;
  if (rel.user && typeof rel.user === "object") put(users, id, { ...users.get(id), ...(rel.user as User) }, MAX_USERS);
  relationships.set(id, { type: Number(rel.type ?? 0), nickname: (rel.nickname ?? null) as string | null });
}

export const RelationshipStore = Object.assign(new FluxStore(), {
  isFriend: (id: string) => (askRelationships(), relationships.get(id)?.type === 1),
  isBlocked: (id: string) => (askRelationships(), relationships.get(id)?.type === 2),
  isIgnored: (_id: string) => false,
  getRelationshipType: (id: string) => (askRelationships(), relationships.get(id)?.type ?? 0),
  getNickname: (id: string) => relationships.get(id)?.nickname ?? undefined,
  getFriendIDs: () => (askRelationships(), [...relationships].filter(([, r]) => r.type === 1).map(([id]) => id)),
  getBlockedIDs: () => [...relationships].filter(([, r]) => r.type === 2).map(([id]) => id),
  getRelationships: () => Object.fromEntries([...relationships].map(([id, r]) => [id, r.type])),
  getPendingCount: () => [...relationships.values()].filter((r) => r.type === 3).length,
});

// Members seen in messages, member chunks and joined guilds.
type Member = Raw & { userId: string; nick?: string | null; roles: string[] };
const members = new Map<string, Map<string, Member>>();
function noteMember(guildId: string, raw: Raw, user?: Raw) {
  const u = (raw.user ?? user) as User | undefined;
  const userId = String(u?.id ?? raw.user_id ?? raw.userId ?? "");
  if (!guildId || !userId) return;
  if (u?.id) put(users, u.id, { ...users.get(u.id), ...u }, MAX_USERS);
  let g = members.get(guildId);
  if (!g) put(members, guildId, (g = new Map()), MAX_MEMBER_GUILDS);
  const { user: _u, ...fields } = raw;
  put(g, userId, {
    ...g.get(userId),
    ...fields,
    userId,
    guildId,
    nick: (raw.nick ?? null) as string | null,
    roles: Array.isArray(raw.roles) ? (raw.roles as string[]) : [],
    joinedAt: raw.joined_at,
    avatar: raw.avatar ?? null,
  }, MAX_MEMBERS_PER_GUILD);
}

export const GuildMemberStore = Object.assign(new FluxStore(), {
  getMember: (guildId: string, userId: string) => (need("members"), members.get(guildId)?.get(userId)),
  getMembers: (guildId: string) => (need("members"), [...(members.get(guildId)?.values() ?? [])]),
  getMemberIds: (guildId: string) => [...(members.get(guildId)?.keys() ?? [])],
  getNick: (guildId: string, userId: string) => members.get(guildId)?.get(userId)?.nick ?? undefined,
  isMember: (guildId: string, userId: string) => !!members.get(guildId)?.has(userId),
  getMutableAllGuildsAndMembers: () => Object.fromEntries([...members].map(([g, m]) => [g, Object.fromEntries(m)])),
});

setVoiceSource((userId) => voiceStates.get(userId)?.channelId ?? null);
setMentionSource({
  id: () => currentUser?.id ?? contextUserId,
  roles: (guildId) => {
    const id = currentUser?.id ?? contextUserId;
    const r = id ? (members.get(guildId)?.get(id) as { roles?: unknown } | undefined)?.roles : undefined;
    return Array.isArray(r) ? r.map(String) : [];
  },
});

// The last messages seen per channel (gateway and what plugins looked at), newest last.
const MESSAGES_PER_CHANNEL = 50;
const messages = new Map<string, Map<string, Raw>>();
export function rememberMessage(m: Raw) {
  if (typeof m?.id !== "string" || typeof m.channel_id !== "string") return;
  let c = messages.get(m.channel_id);
  if (c) put(messages, m.channel_id, c, MAX_MESSAGE_CHANNELS);
  else put(messages, m.channel_id, (c = new Map()), MAX_MESSAGE_CHANNELS);
  const old = c.get(m.id);
  // An edit keeps its place: the list stays in id order, as Discord's does.
  if (old) {
    c.set(m.id, { ...old, ...m });
    return;
  }
  let last: string | undefined;
  for (const k of c.keys()) last = k;
  c.set(m.id, m);
  if (last !== undefined && byId(m.id, last) < 0) {
    const ordered = [...c.entries()].sort(([a], [b]) => byId(a, b));
    c.clear();
    for (const [k, v] of ordered) c.set(k, v);
  }
  while (c.size > MESSAGES_PER_CHANNEL) c.delete(c.keys().next().value as string);
}
// Snowflakes as numbers, compared without BigInt: a longer id is a later one.
const byId = (a: string, b: string) => a.length - b.length || (a < b ? -1 : a > b ? 1 : 0);

/**
 * Messages a fetch for `channelId` returned (Discord lists them newest first), merged with the
 * ones seen, in time order. Keeps as many as the fetch brought, up to 100, so a plugin that
 * fetched 100 reads them all right after.
 */
export function rememberFetched(channelId: string, list: unknown) {
  if (!Array.isArray(list)) return;
  const fresh = list.filter((m): m is Raw => !!m && typeof m === "object" && typeof (m as Raw).id === "string" && (m as Raw).channel_id === channelId);
  if (!fresh.length) return;
  const all = new Map<string, Raw>(messages.get(channelId) ?? []);
  for (const m of fresh) {
    const id = m.id as string;
    const old = all.get(id);
    all.set(id, old ? { ...old, ...m } : m);
  }
  const keep = Math.max(MESSAGES_PER_CHANNEL, Math.min(fresh.length, 100));
  const ordered = [...all.entries()].sort(([a], [b]) => byId(a, b)).slice(-keep);
  put(messages, channelId, new Map(ordered), MAX_MESSAGE_CHANNELS);
}

function messageView(channelId: string) {
  const list = () => [...(messages.get(channelId)?.values() ?? [])].map((m) => toMessage(m));
  return {
    toArray: list,
    get _array() {
      return list();
    },
    // Undefined while nothing is cached: Phoenix only knows messages seen since it started.
    get _map() {
      const l = list();
      return l.length ? Object.fromEntries(l.map((m) => [m.id, m])) : undefined;
    },
    get length() {
      return messages.get(channelId)?.size ?? 0;
    },
    forEach: (fn: (m: unknown, i: number) => void) => list().forEach(fn),
    filter: (fn: (m: unknown) => boolean) => list().filter(fn),
    map: <T>(fn: (m: unknown) => T) => list().map(fn),
    some: (fn: (m: unknown) => boolean) => list().some(fn),
    every: (fn: (m: unknown) => boolean) => list().every(fn),
    find: (fn: (m: unknown) => boolean) => list().find(fn),
    findNewest: (fn: (m: unknown) => boolean) => list().reverse().find(fn),
    reduce: <T>(fn: (acc: T, m: unknown) => T, init: T) => list().reduce(fn, init),
    first: () => list()[0],
    last: () => list().at(-1),
    get: (id: string) => {
      const m = messages.get(channelId)?.get(id);
      return m ? toMessage(m) : undefined;
    },
    has: (id: string) => !!messages.get(channelId)?.has(id),
    hasPresent: () => true,
    ready: true,
    hasMoreBefore: true,
    hasMoreAfter: false,
  };
}

export const MessageStore = Object.assign(new FluxStore(), {
  getMessage: (channelId: string, id: string) => {
    const m = messages.get(channelId)?.get(id);
    return m ? toMessage(m) : undefined;
  },
  getMessages: (channelId: string) => messageView(channelId),
  getRawMessages: (channelId: string) => Object.fromEntries(messages.get(channelId) ?? []),
  hasPresent: (_channelId: string) => true,
  hasCurrentUserSentMessage: (channelId: string) =>
    !!currentUser && [...(messages.get(channelId)?.values() ?? [])].some((m) => (m.author as Raw | undefined)?.id === currentUser!.id),
});

// Discord's permission bits (resources/permissions#permissions-bitwise-permission-flags).
export const PermissionsBits: Record<string, bigint> = {
  CREATE_INSTANT_INVITE: 1n << 0n,
  KICK_MEMBERS: 1n << 1n,
  BAN_MEMBERS: 1n << 2n,
  ADMINISTRATOR: 1n << 3n,
  MANAGE_CHANNELS: 1n << 4n,
  MANAGE_GUILD: 1n << 5n,
  ADD_REACTIONS: 1n << 6n,
  VIEW_AUDIT_LOG: 1n << 7n,
  PRIORITY_SPEAKER: 1n << 8n,
  STREAM: 1n << 9n,
  VIEW_CHANNEL: 1n << 10n,
  SEND_MESSAGES: 1n << 11n,
  SEND_TTS_MESSAGES: 1n << 12n,
  MANAGE_MESSAGES: 1n << 13n,
  EMBED_LINKS: 1n << 14n,
  ATTACH_FILES: 1n << 15n,
  READ_MESSAGE_HISTORY: 1n << 16n,
  MENTION_EVERYONE: 1n << 17n,
  USE_EXTERNAL_EMOJIS: 1n << 18n,
  VIEW_GUILD_INSIGHTS: 1n << 19n,
  CONNECT: 1n << 20n,
  SPEAK: 1n << 21n,
  MUTE_MEMBERS: 1n << 22n,
  DEAFEN_MEMBERS: 1n << 23n,
  MOVE_MEMBERS: 1n << 24n,
  USE_VAD: 1n << 25n,
  CHANGE_NICKNAME: 1n << 26n,
  MANAGE_NICKNAMES: 1n << 27n,
  MANAGE_ROLES: 1n << 28n,
  MANAGE_WEBHOOKS: 1n << 29n,
  MANAGE_GUILD_EXPRESSIONS: 1n << 30n,
  USE_APPLICATION_COMMANDS: 1n << 31n,
  REQUEST_TO_SPEAK: 1n << 32n,
  MANAGE_EVENTS: 1n << 33n,
  MANAGE_THREADS: 1n << 34n,
  CREATE_PUBLIC_THREADS: 1n << 35n,
  CREATE_PRIVATE_THREADS: 1n << 36n,
  USE_EXTERNAL_STICKERS: 1n << 37n,
  SEND_MESSAGES_IN_THREADS: 1n << 38n,
  USE_EMBEDDED_ACTIVITIES: 1n << 39n,
  MODERATE_MEMBERS: 1n << 40n,
  VIEW_CREATOR_MONETIZATION_ANALYTICS: 1n << 41n,
  USE_SOUNDBOARD: 1n << 42n,
  CREATE_GUILD_EXPRESSIONS: 1n << 43n,
  CREATE_EVENTS: 1n << 44n,
  USE_EXTERNAL_SOUNDS: 1n << 45n,
  SEND_VOICE_MESSAGES: 1n << 46n,
  SEND_POLLS: 1n << 49n,
  USE_EXTERNAL_APPS: 1n << 50n,
};

// Phoenix has no permission math for plugins: a channel the client showed is one you can see,
// and anything else is answered "no" so a plugin never acts where it may not.
export const PermissionStore = Object.assign(new FluxStore(), {
  can: (perm: bigint, channel: unknown) => {
    const id = channel && typeof channel === "object" ? (channel as { id?: string }).id : undefined;
    if (!id || !channels.has(id)) return false;
    return perm === PermissionsBits.VIEW_CHANNEL || perm === PermissionsBits.READ_MESSAGE_HISTORY;
  },
  canBasicChannel: () => false,
  // Discord returns a bit field here, and plugins mask it (perms & PermissionsBits.X), so this
  // stays a bigint that agrees with can().
  getChannelPermissions: (channel: unknown) => {
    const id = channel && typeof channel === "object" ? (channel as { id?: string }).id : undefined;
    return id && channels.has(id) ? PermissionsBits.VIEW_CHANNEL | PermissionsBits.READ_MESSAGE_HISTORY : 0n;
  },
  getGuildPermissions: (_guild?: unknown) => 0n,
});

// Presences: others from PRESENCE_UPDATE and joined guilds, yours from SESSIONS_REPLACE.
const presences = new Map<string, { status: string; activities: Raw[]; clientStatus?: Raw }>();
function notePresence(raw: Raw) {
  const id = String((raw.user as Raw | undefined)?.id ?? raw.user_id ?? "");
  if (!id) return;
  put(presences, id, {
    status: String(raw.status ?? "offline"),
    activities: Array.isArray(raw.activities) ? (raw.activities as Raw[]) : [],
    clientStatus: raw.client_status as Raw | undefined,
  }, MAX_PRESENCES);
}
function noteSessions(sessions: unknown) {
  const me = currentUser?.id;
  if (!me || !Array.isArray(sessions) || !sessions.length) return;
  const all = sessions as Raw[];
  const active = all.find((s) => s.active === true) ?? all.find((s) => s.session_id === "all") ?? all[0];
  put(presences, me, {
    status: String(active.status ?? "online"),
    activities: Array.isArray(active.activities) ? (active.activities as Raw[]) : [],
  }, MAX_PRESENCES);
}

export const PresenceStore = Object.assign(new FluxStore(), {
  getStatus: (id: string) => (id !== currentUser?.id && need("presences"), presences.get(id)?.status ?? "offline"),
  getActivities: (id: string) => (id !== currentUser?.id && need("presences"), presences.get(id)?.activities ?? []),
  getPrimaryActivity: (id: string) => presences.get(id)?.activities?.[0],
  getClientStatus: (id: string) => presences.get(id)?.clientStatus ?? {},
  isMobileOnline: (id: string) => (presences.get(id)?.clientStatus as Raw | undefined)?.mobile === "online",
  getState: () => ({ statuses: Object.fromEntries([...presences].map(([id, p]) => [id, p.status])) }),
});

// Sets `obj[key]` to `value`, or, when it is unknown, to a getter that throws `why`. That getter is
// left out of copies and JSON, so only code that reads the field stops.
function knownOr(obj: Raw, key: string, value: unknown, why: string) {
  if (value !== undefined) {
    obj[key] = value;
    return;
  }
  Object.defineProperty(obj, key, {
    enumerable: false,
    configurable: true,
    get() {
      throw new Error(why);
    },
  });
}

export const SpotifyStore = Object.assign(new FluxStore(), {
  getActivity: () => (currentUser ? presences.get(currentUser.id)?.activities.find((a) => a.type === 2 && a.name === "Spotify") : undefined),
  getTrack: () => {
    const a = SpotifyStore.getActivity() as Raw | undefined;
    if (!a) return null;
    const assets = (a.assets ?? {}) as Raw;
    const image = typeof assets.large_image === "string" && assets.large_image.startsWith("spotify:")
      ? `https://i.scdn.co/image/${assets.large_image.slice(8)}`
      : undefined;
    // The presence carries album and artist ids only when Discord sent them. Without one, reading
    // it throws, so a command that shares the link stops instead of posting a dead one.
    const meta = (a.metadata ?? {}) as Raw;
    const albumId = typeof meta.album_id === "string" && meta.album_id ? meta.album_id : undefined;
    const artistIds = Array.isArray(meta.artist_ids) ? (meta.artist_ids as unknown[]) : [];
    const album: Raw = { name: assets.large_text, image: image ? { url: image, height: 640, width: 640 } : undefined };
    knownOr(album, "id", albumId, "this album's Spotify link isn't known");
    const artists = String(a.state ?? "")
      .split("; ")
      .filter(Boolean)
      .map((name, i) => {
        const id = typeof artistIds[i] === "string" && artistIds[i] ? (artistIds[i] as string) : undefined;
        const artist: Raw = { id, name, href: id ? `https://api.spotify.com/v1/artists/${id}` : undefined, type: "artist" };
        knownOr(artist, "external_urls", id ? { spotify: `https://open.spotify.com/artist/${id}` } : undefined, `${name}'s Spotify link isn't known`);
        return artist;
      });
    return {
      id: a.sync_id,
      name: a.details,
      duration: 0,
      isLocal: false,
      type: "track",
      album,
      artists,
    };
  },
  getPlayerState: () => undefined,
  getActiveSocketAndDevice: () => undefined,
  shouldShowActivity: () => true,
});

// Voice states, keyed by user, from VOICE_STATE_UPDATE and joined guilds.
type VoiceState = Raw & { userId: string; channelId: string | null; guildId?: string | null; sessionId?: string };
const voiceStates = new Map<string, VoiceState>();
export function toVoiceState(raw: Raw, guildId?: string): VoiceState {
  return {
    userId: String(raw.user_id ?? (raw.member as Raw | undefined)?.user_id ?? ""),
    channelId: (raw.channel_id ?? null) as string | null,
    guildId: (raw.guild_id ?? guildId ?? null) as string | null,
    sessionId: raw.session_id as string | undefined,
    mute: raw.mute === true,
    deaf: raw.deaf === true,
    selfMute: raw.self_mute === true,
    selfDeaf: raw.self_deaf === true,
    selfVideo: raw.self_video === true,
    selfStream: raw.self_stream === true,
    suppress: raw.suppress === true,
    requestToSpeakTimestamp: raw.request_to_speak_timestamp ?? null,
  };
}
function noteVoice(raw: Raw, guildId?: string) {
  const v = toVoiceState(raw, guildId);
  if (!v.userId) return;
  if (raw.member && typeof raw.member === "object" && v.guildId) noteMember(v.guildId, raw.member as Raw);
  if (v.channelId) voiceStates.set(v.userId, v);
  else voiceStates.delete(v.userId);
}

export const VoiceStateStore = Object.assign(new FluxStore(), {
  getVoiceStateForUser: (userId: string) => voiceStates.get(userId),
  getVoiceState: (guildId: string | null, userId: string) => {
    const v = voiceStates.get(userId);
    return v && (guildId === null || v.guildId === guildId) ? v : undefined;
  },
  getVoiceStatesForChannel: (channelId: string) =>
    Object.fromEntries([...voiceStates].filter(([, v]) => v.channelId === channelId)),
  getVoiceStates: (guildId?: string) => Object.fromEntries([...voiceStates].filter(([, v]) => !guildId || v.guildId === guildId)),
  getAllVoiceStates: () => {
    const out: Record<string, Record<string, VoiceState>> = {};
    for (const [id, v] of voiceStates) (out[v.guildId ?? "@me"] ??= {})[id] = v;
    return out;
  },
  getCurrentClientVoiceChannelId: (guildId?: string) => {
    const me = currentUser?.id;
    const v = me ? voiceStates.get(me) : undefined;
    return v && (!guildId || v.guildId === guildId) ? v.channelId : null;
  },
  isInChannel: (channelId: string, userId?: string) => {
    const id = userId ?? currentUser?.id;
    return !!id && voiceStates.get(id)?.channelId === channelId;
  },
});

// Notification settings per guild, from READY.
const guildSettings = new Map<string, Raw>();
function noteGuildSettings(raw: Raw) {
  const id = String(raw.guild_id ?? "null");
  guildSettings.set(id, raw);
}
function muted(raw: Raw | undefined): boolean {
  if (!raw?.muted) return false;
  const until = (raw.mute_config as Raw | undefined)?.end_time;
  return !until || Date.parse(String(until)) > Date.now();
}
function channelOverride(guildId: string | null, channelId: string): Raw | undefined {
  const list = guildSettings.get(String(guildId ?? "null"))?.channel_overrides;
  return Array.isArray(list) ? (list as Raw[]).find((o) => o.channel_id === channelId) : undefined;
}

export const UserGuildSettingsStore = Object.assign(new FluxStore(), {
  isMuted: (guildId: string | null) => muted(guildSettings.get(String(guildId ?? "null"))),
  isChannelMuted: (guildId: string | null, channelId: string) => muted(channelOverride(guildId, channelId)),
  isCategoryMuted: (guildId: string | null, channelId: string) => {
    const parent = channels.get(channelId)?.parent_id;
    return typeof parent === "string" ? muted(channelOverride(guildId, parent)) : false;
  },
  isSuppressEveryoneEnabled: (guildId: string) => guildSettings.get(guildId)?.suppress_everyone === true,
  isSuppressRolesEnabled: (guildId: string) => guildSettings.get(guildId)?.suppress_roles === true,
  getMessageNotifications: (guildId: string) => Number(guildSettings.get(guildId)?.message_notifications ?? 1),
  allowAllMessages: (channel: { guild_id?: string }) => Number(guildSettings.get(String(channel?.guild_id))?.message_notifications ?? 1) === 0,
});

// Guild emojis from joined guilds.
const guildEmojis = new Map<string, Raw[]>();
export const EmojiStore = Object.assign(new FluxStore(), {
  getGuildEmoji: (guildId: string) => guildEmojis.get(guildId) ?? [],
  getGuilds: () => Object.fromEntries([...guildEmojis].map(([g, e]) => [g, { id: g, emojis: e }])),
  getCustomEmojiById: (id: string) => {
    for (const list of guildEmojis.values()) {
      const hit = list.find((e) => e.id === id);
      if (hit) return hit;
    }
    return undefined;
  },
  getUsableCustomEmojiById: (id: string) => EmojiStore.getCustomEmojiById(id),
  searchWithoutFetchingLatest: () => ({ unlocked: [], locked: [] }),
});

export const WindowStore = Object.assign(new FluxStore(), {
  // Where the OS can't tell, Discord counts as focused.
  isFocused: () => phoenix.ui.isFocused?.() ?? true,
  isVisible: () => true,
  windowSize: () => ({ width: 1280, height: 720 }),
});

// Known only for the message being sent: the send's request shows whether it is a reply.
export const PendingReplyStore = Object.assign(new FluxStore(), {
  getPendingReply: (channelId: string) => pendingReply(channelId) ?? undefined,
});

export const UserAffinitiesStore = Object.assign(new FluxStore(), {
  getUserAffinities: () => [] as Raw[],
  getUserAffinitiesMap: () => new Map<string, Raw>(),
  getUserAffinitiesUserIds: () => new Set<string>(),
});

const profiles = new Map<string, Raw>();
export const UserProfileStore = Object.assign(new FluxStore(), {
  getUserProfile: (id: string) => profiles.get(id),
  getGuildMemberProfile: () => undefined,
  isFetchingProfile: () => false,
});
export function rememberProfile(id: string, profile: Raw) {
  profiles.set(id, profile);
}

export const ChannelActionCreators = {
  async getOrEnsurePrivateChannel(userId: string): Promise<string> {
    const known = ChannelStore.getDMFromUserId(userId);
    if (known) return known;
    const r = await phoenix.discord.post("/users/@me/channels", { recipients: [userId] });
    if (!r.ok) throw new Error(`could not open a DM (${r.status})`);
    const channel = mergeChannel(r.json<Raw>());
    if (!channel) throw new Error("Discord sent no channel");
    return channel.id;
  },
  openPrivateChannel(userId: string) {
    return ChannelActionCreators.getOrEnsurePrivateChannel(userId);
  },
};

// Raw SQL escape hatch for plugins/stores that want to query the cache themselves.
export function sql<Row = Record<string, unknown>>(query: string, ...args: unknown[]) {
  return phoenix.stores.sql<Row>(query, ...args);
}

// No warm-up at module load: importing the stores must stay side-effect free (the speedproof
// sandbox reuses them). common.ts, the module plugins actually import, calls warm() once.
