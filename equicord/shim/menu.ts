// SPDX-License-Identifier: GPL-3.0-or-later
// Equicord's context menu API (PORT-PLAN 2.1 #4). Discord's menus are React trees that plugins
// patch by pushing Menu.MenuItem elements into a group; Phoenix has native menus that take rows:
// the message menu through phoenix.ui.addMessageAction, and the menus on a person, a channel and
// a server through phoenix.ui.addMenuAction. So a patch is run against a stand-in of the Discord
// menu it was written for (its groups and the ids plugins look for: copy-text, reply,
// user-profile, mark-channel-read, privacy, ...) and every row it adds becomes a Phoenix row:
//   - at registration, the patch runs once on a sample (message, user, channel or server) to
//     learn its rows (labels);
//   - visible(ctx) runs it again on the real one and checks the row is still there;
//   - onPress(ctx) runs it again and calls that row's `action`;
//   - rows the sample did not show (a "Remove" that only appears once something was added) go
//     under one row named after the plugin, which runs the only one or offers a choice.
// Submenus become Phoenix submenus. The navIds Discord opens on a person (user-context and the
// profile's menus), a channel (channel-context, thread-context, gdm-context,
// channel-category-context) and a server (guild-context, guild-header-popout) map onto those
// three Phoenix menus; a channel's type picks which of its navIds a channel menu runs, as Discord
// opens a different menu per type. Other menus have no Phoenix surface and are logged once.
// ContextMenuApi.openContextMenu (a menu a plugin opens itself) becomes a phoenix.ui.choose list
// of the rows.

import { createElement } from "./react";
import { HookHost, LABEL_MAX, claimActionLabel, fitLabel, isEl, primeAccessories, marker, markerName, resolve, shortLabel, toText, walk, warnOnce, type El } from "./render";
import { fromContext, sampleMessage, toMessage, toUser, type MessageModel } from "./message";
import { ChannelStore, GuildStore, SelectedGuildStore, UserStore, Channel, channelOf, noteContext } from "./stores";
import { state } from "./state";

type Children = unknown[];
export type NavContextMenuPatchCallback = (children: Children, ...args: unknown[]) => unknown;

// Menu components. Each is a marker: the shim reads its props instead of drawing it.
export const Menu = {
  Menu: marker("Menu"),
  MenuItem: marker("MenuItem"),
  MenuCheckboxItem: marker("MenuCheckboxItem"),
  MenuRadioItem: marker("MenuRadioItem"),
  MenuControlItem: marker("MenuControlItem"),
  MenuGroup: marker("MenuGroup"),
  MenuSeparator: marker("MenuSeparator"),
  MenuSliderControl: marker("MenuSliderControl"),
  MenuSearchControl: marker("MenuSearchControl"),
};

const ITEM_MARKERS = new Set(["MenuItem", "MenuCheckboxItem", "MenuRadioItem"]);

/** Equicord's helper: the children array of the group that holds an item with this id. */
export function findGroupChildrenByChildId(id: string | string[], children: Children, matchSubstring = false): Children | null {
  const matches = (childId: unknown) => {
    if (typeof childId !== "string") return false;
    const ids = Array.isArray(id) ? id : [id];
    return ids.some((want) => (matchSubstring ? childId.includes(want) : childId === want));
  };
  for (const child of children) {
    if (child === null || child === undefined) continue;
    if (Array.isArray(child)) {
      const found = findGroupChildrenByChildId(id, child, matchSubstring);
      if (found !== null) return found;
    }
    const props = isEl(child) ? child.props : undefined;
    if (props && matches(props.id)) return children;
    let next = props?.children;
    if (next) {
      if (!Array.isArray(next)) {
        next = [next];
        props!.children = next;
      }
      const found = findGroupChildrenByChildId(id, next as Children, matchSubstring);
      if (found !== null) return found;
    }
  }
  return null;
}

const BASELINE = Symbol.for("phoenix.shim.menuBaseline");

function baseItem(id: string, label: string) {
  const el = createElement(Menu.MenuItem, { id, label, action() {} }) as El & { [BASELINE]?: true };
  el[BASELINE] = true;
  return el;
}

/** Discord's message menu, as far as plugins look into it: its groups and their item ids. */
function messageMenuBaseline(): Children {
  const group = (...items: El[]) => createElement(Menu.MenuGroup, null, ...items);
  return [
    group(baseItem("add-reaction", "Add Reaction"), baseItem("quick-reactions", "Quick Reactions")),
    group(
      baseItem("edit", "Edit Message"),
      baseItem("reply", "Reply"),
      baseItem("forward", "Forward"),
      baseItem("create-thread", "Create Thread"),
      baseItem("copy-text", "Copy Text"),
      baseItem("translate", "Translate"),
      baseItem("mark-unread", "Mark Unread"),
      baseItem("copy-link", "Copy Message Link"),
      baseItem("copy-native-link", "Copy Link"),
      baseItem("pin", "Pin Message"),
      baseItem("delete", "Delete Message"),
    ),
    group(baseItem("devmode-copy-id-message", "Copy Message ID")),
  ];
}

interface Row {
  key: string;
  label: string;
  danger: boolean;
  action?: (e?: unknown) => unknown;
  sub: Row[];
}

const fakeEvent = () => ({
  preventDefault() {},
  stopPropagation() {},
  shiftKey: false,
  ctrlKey: false,
  altKey: false,
  metaKey: false,
  button: 0,
  target: null,
  currentTarget: null,
});

function rowsOf(tree: unknown, pluginName: string): Row[] {
  const rows: Row[] = [];
  const visit = (n: unknown, into: Row[]) => {
    if (Array.isArray(n)) {
      for (const c of n) visit(c, into);
      return;
    }
    if (!isEl(n)) return;
    if ((n as { [BASELINE]?: true })[BASELINE]) return;
    const name = markerName(n.type);
    if (name && ITEM_MARKERS.has(name)) {
      const p = n.props;
      const raw = typeof p.label === "string" ? p.label : toText(p.label);
      const id = typeof p.id === "string" ? p.id : raw;
      const text = shortLabel(raw, pluginName, 99);
      // A checkbox row says what pressing it does, or when that doesn't fit, its name with "(on)"
      // while it is checked (pressing an unchecked row turns it on).
      const verb = `${p.checked ? "Turn off" : "Turn on"} ${text}`;
      const label =
        name !== "MenuCheckboxItem" ? fitLabel(text)
        : verb.length <= LABEL_MAX ? verb
        : p.checked ? `${fitLabel(text, LABEL_MAX - 5)} (on)`
        : fitLabel(text);
      const row: Row = {
        key: String(id || text),
        label,
        danger: p.color === "danger",
        action: typeof p.action === "function" ? (p.action as Row["action"]) : undefined,
        sub: [],
      };
      if (p.children) visit(p.children, row.sub);
      into.push(row);
      return;
    }
    visit(n.props.children, into);
  };
  visit(tree, rows);
  return rows;
}

/**
 * Runs a menu patch on a fresh copy of a menu (`baseline`) and returns the rows it added. Hooks
 * run, effects don't stay.
 */
function runPatch(
  patch: NavContextMenuPatchCallback,
  props: Record<string, unknown>,
  pluginName: string,
  baseline: () => Children = messageMenuBaseline,
): Row[] {
  const children = baseline();
  const host = new HookHost(() => {});
  try {
    host.render(() =>
      host.component("menu-patch", () => {
        patch(children, props);
        return null;
      }),
    );
  } catch (e) {
    warnOnce(`${pluginName}: a ${String(props.navId ?? "message")} menu patch failed`, e);
    return [];
  } finally {
    host.dispose();
  }
  const out = resolve(children, null);
  return rowsOf(out, pluginName);
}

// The props Discord's message menu is opened with (Equicord hands them to a patch as its second
// argument): the message and its channel are always set there, so a channel the cache hasn't
// seen yet is still a channel record here.
function menuProps(message: MessageModel, href = true): Record<string, unknown> {
  const guildId = typeof message.guild_id === "string" ? message.guild_id : undefined;
  const channel = channelOf(message.channel_id, guildId);
  const url = href ? /https?:\/\/[^\s<>)]+/.exec(message.content)?.[0] : undefined;
  return {
    message,
    msg: message,
    channel,
    channelId: message.channel_id,
    messageId: message.id,
    guildId: channel.guild_id,
    itemHref: url,
    itemSrc: undefined,
    target: null,
    navId: "message",
  };
}

function ctxMessage(ctx: Phoenix.MessageContext): MessageModel {
  noteContext(ctx);
  return fromContext(ctx);
}

function findRow(rows: Row[], path: string[]): Row | undefined {
  let list = rows;
  let hit: Row | undefined;
  for (const key of path) {
    hit = list.find((r) => r.key === key);
    if (!hit) return undefined;
    list = hit.sub;
  }
  return hit;
}

function press(row: Row | undefined, pluginName: string, missing = "That option is not available for this message") {
  if (!row?.action) {
    phoenix.ui.toast(missing);
    return;
  }
  try {
    const r = row.action(fakeEvent());
    if (r && typeof (r as Promise<unknown>).then === "function") {
      (r as Promise<unknown>).then(undefined, (e) => phoenix.log.error(`[${pluginName}] menu action failed:`, String(e)));
    }
  } catch (e) {
    phoenix.log.error(`[${pluginName}] menu action failed:`, String(e));
  }
}

/** A Phoenix menu row as both addMessageAction and addMenuAction take it, for context `C`. */
interface RowOptions<C> {
  label: string;
  danger?: boolean;
  visible?(ctx: C): boolean;
  onPress?(ctx: C): void;
  children?: { label: string; danger?: boolean; onPress(ctx: C): void }[];
  relabel?(ctx: C): (string | { label: string; danger?: boolean })[];
}

interface Surface<C> {
  pluginName: string;
  /** The rows the sample showed, registered by label. */
  probe: Row[];
  /** The rows the patch adds for the real thing the menu is on. */
  rowsFor(ctx: C): Row[];
  add(options: RowOptions<C>): () => void;
  /** Whether a row's label is still free (false: another surface of the plugin shows it). */
  claim(label: string): boolean;
  /** Runs before a press. */
  before?(ctx: C): void;
  /** Ask the rows for submenu labels as the submenu opens (addMenuAction only). */
  relabel: boolean;
  missing: string;
}

/** Turns the rows of a patch into Phoenix rows on one surface. Returns the remover. */
function registerRows<C>(s: Surface<C>): () => void {
  const removers: Array<() => void> = [];
  const seen = new Set<string>();
  const run = (ctx: C, path: string[]) => {
    s.before?.(ctx);
    press(findRow(s.rowsFor(ctx), path), s.pluginName, s.missing);
  };
  for (const row of s.probe) {
    if (seen.has(row.key)) continue;
    seen.add(row.key);
    if (!s.claim(row.label)) continue;
    const key = row.key;
    const options: RowOptions<C> = {
      label: row.label,
      danger: row.danger,
      visible: (ctx) => !!findRow(s.rowsFor(ctx), [key]),
    };
    if (row.sub.length) {
      const subs = row.sub;
      options.children = subs.map((child) => ({
        label: child.label,
        danger: child.danger,
        onPress: (ctx: C) => run(ctx, [key, child.key]),
      }));
      // A checkbox row inside says what pressing it does for this one ("Turn off ...").
      if (s.relabel) {
        options.relabel = (ctx) => {
          const now = findRow(s.rowsFor(ctx), [key])?.sub ?? [];
          return subs.map((child) => {
            const hit = now.find((r) => r.key === child.key) ?? child;
            return { label: hit.label, danger: hit.danger };
          });
        };
      }
    } else {
      options.onPress = (ctx) => run(ctx, [key]);
    }
    removers.push(s.add(options));
  }
  // Rows the sample did not show (all of them, when the patch looks for something the sample
  // lacks): one row named after the plugin, shown where the patch adds such rows, that runs the
  // only one or offers a choice.
  const unseen = (ctx: C) => s.rowsFor(ctx).filter((r) => !seen.has(r.key));
  removers.push(
    s.add({
      label: shortLabel(s.pluginName, s.pluginName),
      visible: (ctx) => unseen(ctx).length > 0,
      onPress: (ctx) => {
        s.before?.(ctx);
        const rows = unseen(ctx).filter((r) => r.action);
        if (rows.length === 1) return press(rows[0], s.pluginName, s.missing);
        if (!rows.length) return press(undefined, s.pluginName, s.missing);
        void phoenix.ui.choose({ title: s.pluginName, options: rows.map((r) => r.label) }).then((i) => {
          if (i >= 0) press(rows[i], s.pluginName, s.missing);
        });
      },
    }),
  );
  return () => {
    for (const r of removers.splice(0)) {
      try {
        r();
      } catch { /* already gone */ }
    }
  };
}

// The sample once bare and once with its link already embedded, so a patch that shows one row or
// its opposite ("Show Embed" / "Remove Embed") registers both.
function messageProbe(patch: NavContextMenuPatchCallback, pluginName: string, href = true): Row[] {
  const channelId = state.selectedChannelId ?? "0";
  const rows = runPatch(patch, menuProps(sampleMessage(channelId), href), pluginName);
  const keys = new Set(rows.map((r) => r.key));
  for (const row of runPatch(patch, menuProps(sampleMessage(channelId, true), href), pluginName)) {
    if (!keys.has(row.key)) rows.push(row);
  }
  return rows;
}

/** The rows a patch adds only because a link was right clicked (`itemHref` set). */
function linkOnlyRows(patch: NavContextMenuPatchCallback, props: Record<string, unknown>, pluginName: string): Row[] {
  const bare = new Set(runPatch(patch, { ...props, itemHref: undefined }, pluginName).map((r) => r.key));
  return runPatch(patch, props, pluginName).filter((r) => !bare.has(r.key));
}

// Discord's message menu opened on a link is the host's "link" menu target, which says which link
// it was. A patch whose rows hang on `itemHref` shows those rows there, for that link, as the
// original does; null when this build has no link target.
function addLinkRows(patch: NavContextMenuPatchCallback, pluginName: string): (() => void) | null {
  const surfaces = phoenix.surfaces;
  if (!surfaces) return null;
  const propsOf = (ctx: SurfaceRowsPayload["context"]) => {
    const message = toMessage(ctx.message, { id: ctx.message_id, channelId: ctx.channel_id });
    return { ...menuProps(message, false), itemHref: ctx.url, itemSrc: ctx.src };
  };
  const rowsFor = (ctx: SurfaceRowsPayload["context"]) => (ctx.url ? linkOnlyRows(patch, propsOf(ctx), pluginName) : []);
  const shown = new Set<string>();
  const removers: Array<() => void> = [];
  try {
    removers.push(surfaces.on("menus", "rows", (payload: SurfaceRowsPayload) => answer(shown, rowsFor(payload.context ?? {})), { target: "link" }));
    removers.push(
      surfaces.on(
        "menus",
        "pressed",
        (payload: SurfaceRowsPayload) => {
          if (!shown.has(payload.id ?? "")) return;
          const ctx = payload.context ?? {};
          primeAccessories({ messageId: ctx.message_id ?? "", channelId: ctx.channel_id ?? null, message: ctx.message } as unknown as Phoenix.MessageContext);
          const path = payload.child ? [payload.id ?? "", payload.child] : [payload.id ?? ""];
          press(findRow(rowsFor(ctx), path), pluginName, "That option is not available for this link");
        },
        { target: "link" },
      ),
    );
  } catch {
    for (const r of removers.splice(0)) r();
    return null;
  }
  return () => {
    for (const r of removers.splice(0)) {
      try {
        r();
      } catch { /* already gone */ }
    }
  };
}

/** Registers a "message" menu patch as Phoenix message actions. Returns the remover. */
export function addMessageMenuPatch(patch: NavContextMenuPatchCallback, pluginName: string): () => void {
  const channelId = state.selectedChannelId ?? "0";
  const onLinks = [false, true].some((embedded) => linkOnlyRows(patch, menuProps(sampleMessage(channelId, embedded)), pluginName).length > 0);
  const linked = onLinks ? addLinkRows(patch, pluginName) : null;
  const href = !linked;
  const off = registerRows<Phoenix.MessageContext>({
    pluginName,
    probe: messageProbe(patch, pluginName, href),
    rowsFor: (ctx) => runPatch(patch, menuProps(ctxMessage(ctx), href), pluginName),
    add: (options) => phoenix.ui.addMessageAction(options as Parameters<Phoenix.Ui["addMessageAction"]>[0]),
    claim: (label) => claimActionLabel(pluginName, label),
    before: primeAccessories,
    relabel: false,
    missing: "That option is not available for this message",
  });
  return linked
    ? () => {
        off();
        linked();
      }
    : off;
}

// ---------------------------------------------------------------------------------------------
// The menus on a person, a channel and a server -> phoenix.ui.addMenuAction

type Target = "user" | "channel" | "guild";

/** Discord's navIds for the menus Phoenix has a row list for, by the Phoenix menu they map to. */
const NAV_TARGETS: Record<string, Target> = {
  "user-context": "user",
  "user-profile-actions": "user",
  "user-profile-overflow-menu": "user",
  "channel-context": "channel",
  "thread-context": "channel",
  "gdm-context": "channel",
  "channel-category-context": "channel",
  "guild-context": "guild",
  "guild-header-popout": "guild",
};

// The menu a person or server row runs when the patch was registered for several: the right
// click menu first, the profile's or the server header's when that is all it has.
const USER_NAVS = ["user-context", "user-profile-actions", "user-profile-overflow-menu"];
const GUILD_NAVS = ["guild-context", "guild-header-popout"];

const SAMPLE_USER = "1000000000000000002";
const SAMPLE_CHANNEL = "1000000000000000003";
const SAMPLE_GUILD = "1000000000000000004";

/** The menu Discord opens on a channel of this type, or null for a DM (that one is the person's). */
function channelNav(type: number | undefined): string | null {
  switch (type) {
    case 1:
      return null;
    case 3:
      return "gdm-context";
    case 4:
      return "channel-category-context";
    case 10:
    case 11:
    case 12:
      return "thread-context";
    default:
      return "channel-context";
  }
}

function channelTypeOf(navId: string): number {
  return navId === "gdm-context" ? 3 : navId === "channel-category-context" ? 4 : navId === "thread-context" ? 11 : 0;
}

function guildOf(id: string): Record<string, unknown> & { id: string } {
  return (GuildStore.getGuild(id) as (Record<string, unknown> & { id: string }) | undefined) ?? { id, name: "", ownerId: "", owner_id: "" };
}

const group = (...items: El[]) => createElement(Menu.MenuGroup, null, ...items) as El;

/** Discord's menu on a person, as far as plugins look into it. */
function userMenuBaseline(userId: string, inDm: boolean): Children {
  return [
    group(
      baseItem("user-profile", "Profile"),
      baseItem("mention", "Mention"),
      baseItem("message-user", "Message"),
      baseItem("call", "Call"),
      baseItem("note", "Add Note"),
      // Only on a DM, where the menu's channel is that DM.
      ...(inDm ? [baseItem("close-dm", "Close DM")] : []),
    ),
    group(baseItem("invite-to-server", "Invite to Server"), baseItem("remove-friend", "Remove Friend"), baseItem("block", "Block")),
    group(baseItem("roles", "Roles")),
    group(baseItem(`devmode-copy-id-${userId}`, "Copy User ID")),
  ];
}

/** Discord's menu on a channel (a thread, a group DM, a category), as far as plugins look into it. */
function channelMenuBaseline(navId: string, channelId: string): Children {
  const last =
    navId === "gdm-context"
      ? group(baseItem("change-icon", "Change Icon"), baseItem("leave-channel", "Leave Group"))
      : group(baseItem("edit-channel", "Edit Channel"), baseItem("delete-channel", "Delete Channel"));
  return [
    group(baseItem("mark-channel-read", "Mark As Read")),
    group(baseItem("favorite", "Favorite"), baseItem("channel-copy-link", "Copy Link")),
    group(baseItem("mute-channel", "Mute Channel"), baseItem("channel-notifications", "Notification Settings")),
    last,
    group(baseItem(`devmode-copy-id-${channelId}`, "Copy Channel ID")),
  ];
}

/** Discord's menu on a server (and the server header's), as far as plugins look into it. */
function guildMenuBaseline(guildId: string): Children {
  return [
    group(baseItem("mark-guild-read", "Mark As Read")),
    group(baseItem("invite-people", "Invite People")),
    group(baseItem("mute-guild", "Mute Server"), baseItem("guild-notifications", "Notification Settings"), baseItem("hide-muted-channels", "Hide Muted Channels")),
    group(baseItem("privacy", "Privacy Settings"), baseItem("guild-settings", "Server Settings")),
    group(baseItem("leave-guild", "Leave Server")),
    group(baseItem(`devmode-copy-id-${guildId}`, "Copy Server ID")),
  ];
}

/** What one target menu row needs: which navId fits an id, and that menu's props and baseline. */
interface TargetMenu {
  /** The navId this patch runs for the thing `id` is, or null when it has none for it. */
  navFor(id: string): string | null;
  /** `guildId` is the menu's own, for a channel the cache hasn't seen. */
  props(navId: string, id: string, guildId?: string): Record<string, unknown>;
  baseline(navId: string, id: string): Children;
  /** The id the registration probe runs on, for `navId`. */
  sample(navId: string): string;
}

function targetMenu(target: Target, navIds: Set<string>): TargetMenu {
  const firstOf = (order: string[]) => order.find((n) => navIds.has(n)) ?? null;
  const common = (navId: string) => ({ navId, target: null, onClose() {}, onSelect: undefined });
  if (target === "user") {
    return {
      navFor: () => firstOf(USER_NAVS),
      props: (navId, id) => {
        const user = toUser(UserStore.getUser(id) ?? { id, username: id === SAMPLE_USER ? "user" : "" })!;
        const guildId = SelectedGuildStore.getGuildId() ?? undefined;
        // A DM's menu has the DM as its channel; in a server, the open channel.
        const dmId = guildId ? undefined : ChannelStore.getDMFromUserId(id);
        const channel = dmId ? channelOf(dmId) : state.selectedChannelId ? channelOf(state.selectedChannelId, guildId) : undefined;
        return { ...common(navId), user, guildId, channel, channelId: channel?.id, userId: id };
      },
      baseline: (_navId, id) => userMenuBaseline(id, !SelectedGuildStore.getGuildId() && !!ChannelStore.getDMFromUserId(id)),
      sample: () => SAMPLE_USER,
    };
  }
  if (target === "guild") {
    return {
      navFor: () => firstOf(GUILD_NAVS),
      props: (navId, id) => ({ ...common(navId), guild: guildOf(id), guildId: id }),
      baseline: (_navId, id) => guildMenuBaseline(id),
      sample: () => state.selectedGuildId ?? SAMPLE_GUILD,
    };
  }
  const samples = new Map<string, Channel>();
  const channelFor = (navId: string, id: string, guildId?: string): Channel => {
    if (id !== SAMPLE_CHANNEL) return channelOf(id, guildId);
    let c = samples.get(navId);
    if (!c) {
      c = new Channel(SAMPLE_CHANNEL);
      c.type = channelTypeOf(navId);
      c.name = "general";
      if (c.type !== 3) c.guild_id = state.selectedGuildId ?? SAMPLE_GUILD;
      samples.set(navId, c);
    }
    return c;
  };
  return {
    navFor: (id) => {
      const nav = channelNav(channelOf(id).type);
      return nav && navIds.has(nav) ? nav : null;
    },
    props: (navId, id, hint) => {
      const channel = channelFor(navId, id, hint);
      const guildId = typeof channel.guild_id === "string" ? channel.guild_id : undefined;
      return { ...common(navId), channel, channelId: channel.id, guild: guildId ? guildOf(guildId) : undefined, guildId };
    },
    baseline: (navId, id) => channelMenuBaseline(navId, id),
    sample: () => SAMPLE_CHANNEL,
  };
}

/** Registers a patch for the navIds of one target menu as Phoenix menu rows. Returns the remover. */
function addTargetMenuPatch(patch: NavContextMenuPatchCallback, target: Target, navIds: Set<string>, pluginName: string): () => void {
  const add = phoenix.ui.addMenuAction;
  if (typeof add !== "function") {
    warnOnce("menus on people, channels and servers need a newer Phoenix");
    return () => {};
  }
  const menu = targetMenu(target, navIds);
  const rowsOn = (navId: string, id: string, guildId?: string) =>
    runPatch(patch, menu.props(navId, id, guildId), pluginName, () => menu.baseline(navId, id));
  // The sample runs every navId the patch was registered for, so a row only one of them shows
  // (a group DM's) still gets its own row.
  const probe: Row[] = [];
  for (const navId of navIds) {
    for (const row of rowsOn(navId, menu.sample(navId))) if (!probe.some((r) => r.key === row.key)) probe.push(row);
  }
  const labels = new Set<string>();
  return registerRows<Phoenix.MenuContext>({
    pluginName,
    probe,
    rowsFor: (ctx) => {
      noteContext({ currentUserId: ctx.currentUserId });
      const navId = menu.navFor(ctx.id);
      return navId ? rowsOn(navId, ctx.id, ctx.guildId) : [];
    },
    add: (options) => add({ target, ...options } as Parameters<NonNullable<Phoenix.Ui["addMenuAction"]>>[0]),
    claim: (label) => {
      const key = label.trim().toLowerCase();
      if (labels.has(key)) return false;
      labels.add(key);
      return true;
    },
    relabel: true,
    missing: target === "user" ? "That option is not available for this person" : `That option is not available for this ${target === "guild" ? "server" : "channel"}`,
  });
}

// ---------------------------------------------------------------------------------------------
// The menus on an image and on a link in a message -> phoenix.surfaces "menus" rows

/** Discord's navIds for the menus the host's `menus` surface has a target for. */
const SURFACE_NAVS: Record<string, "image" | "link"> = {
  "image-context": "image",
  "attachment-link-context": "link",
};

// Menus Discord's desktop client builds where the host has no hook yet.
const UNHOOKED_NAVS = new Set(["textarea-context", "expression-picker", "search-results", "user-settings-cog", "dev-context", "stream-context"]);

interface SurfaceRowsPayload {
  target: string;
  id?: string;
  child?: string;
  context: { message_id?: string; channel_id?: string; url?: string; src?: string; message?: unknown };
}

// A plugin's `pressed` listeners on one target all hear each of its presses there, so each answers
// only for the rows it showed last.
/** A patch's rows as a `menus` surface answers them, noting their ids in `shown`. */
function answer(shown: Set<string>, rows: Row[]) {
  const out = rows
    .filter((r) => r.action || r.sub.length)
    .map((r) => ({
      id: r.key,
      label: r.label,
      danger: r.danger || undefined,
      children: r.sub.length ? r.sub.map((c) => ({ id: c.key, label: c.label })) : undefined,
    }));
  shown.clear();
  for (const r of out) shown.add(r.id);
  return out;
}

/** The props an image or link menu patch gets, from what the host read off the menu. */
function surfaceProps(navId: string, ctx: SurfaceRowsPayload["context"]): Record<string, unknown> {
  const url = ctx.src ?? ctx.url;
  const message = ctx.message && typeof ctx.message === "object" ? fromContext(ctx.message as Phoenix.MessageContext) : undefined;
  return {
    navId,
    target: null,
    onClose() {},
    message,
    channel: message ? channelOf(message.channel_id) : undefined,
    src: ctx.src,
    href: url,
    itemSrc: ctx.src,
    itemHref: ctx.url ?? ctx.src,
    attachmentUrl: url,
  };
}

/** Registers an image or link menu patch as `menus` surface rows. Returns the remover. */
function addSurfaceMenuPatch(patch: NavContextMenuPatchCallback, navId: string, pluginName: string): () => void {
  const surfaces = phoenix.surfaces;
  const target = SURFACE_NAVS[navId];
  if (!surfaces) {
    warnOnce(`the "${navId}" menu needs a newer Phoenix`);
    return () => {};
  }
  const rowsFor = (ctx: SurfaceRowsPayload["context"]) => runPatch(patch, surfaceProps(navId, ctx), pluginName, () => []);
  const shown = new Set<string>();
  const removers: Array<() => void> = [];
  try {
    removers.push(
      surfaces.on(
        "menus",
        "rows",
        (payload: SurfaceRowsPayload) =>
          answer(shown, rowsFor(payload.context ?? {})),
        { target },
      ),
    );
    removers.push(
      surfaces.on(
        "menus",
        "pressed",
        (payload: SurfaceRowsPayload) => {
          if (!shown.has(payload.id ?? "")) return;
          const path = payload.child ? [payload.id ?? "", payload.child] : [payload.id ?? ""];
          press(findRow(rowsFor(payload.context ?? {}), path), pluginName, `That option is not available for this ${target}`);
        },
        { target },
      ),
    );
  } catch (e) {
    warnOnce(`the "${navId}" menu is not available in this Discord build`, e);
  }
  return () => {
    for (const r of removers.splice(0)) {
      try {
        r();
      } catch { /* already gone */ }
    }
  };
}

const surfaceLive = new Map<NavContextMenuPatchCallback, Map<string, () => void>>();

// addContextMenuPatch keeps Equicord's registry; "message" patches become message rows, and the
// navIds in NAV_TARGETS rows of the menu they map to. One patch registered for several navIds of
// one menu (user-context and user-profile-actions, channel-context and gdm-context) is one set of
// rows that runs the navId fitting what the menu was opened on.
const patches = new Map<string, Set<NavContextMenuPatchCallback>>();
const live = new Map<NavContextMenuPatchCallback, () => void>();
interface TargetGroup {
  navIds: Set<string>;
  owner: string;
  remove?: () => void;
}
const targetGroups = new Map<NavContextMenuPatchCallback, Map<Target, TargetGroup>>();
let ownerName = "Plugin";

export function setMenuOwner(name: string) {
  ownerName = name || ownerName;
}

// A profile's menus and the server header's are their own menus on Discord but the same Phoenix
// menu as the right click one, so a plugin patching both (with a patch each) would show its rows
// twice: the patch for the right click menu wins there.
const SECONDARY_NAVS = new Set(["user-profile-actions", "user-profile-overflow-menu", "guild-header-popout"]);
const isPrimary = (g: TargetGroup) => [...g.navIds].some((n) => !SECONDARY_NAVS.has(n));

/** Whether another patch of the same plugin covers `target`'s right click menu, which `g` doesn't. */
function shadowed(patch: NavContextMenuPatchCallback, target: Target, g: TargetGroup): boolean {
  if (isPrimary(g)) return false;
  for (const [other, byTarget] of targetGroups) {
    const o = other !== patch ? byTarget.get(target) : undefined;
    if (o && o.owner === g.owner && isPrimary(o)) return true;
  }
  return false;
}

/** The same plugin's patches on `target` that only cover secondary navIds. */
function secondaries(patch: NavContextMenuPatchCallback, target: Target, owner: string): NavContextMenuPatchCallback[] {
  const out: NavContextMenuPatchCallback[] = [];
  for (const [other, byTarget] of targetGroups) {
    const o = other !== patch ? byTarget.get(target) : undefined;
    if (o && o.owner === owner && !isPrimary(o)) out.push(other);
  }
  return out;
}

/** Registers the patch's rows on `target` again, for the navIds it now has there. */
function syncTarget(patch: NavContextMenuPatchCallback, target: Target, cascade = true) {
  const byTarget = targetGroups.get(patch);
  const g = byTarget?.get(target);
  if (!byTarget || !g) return;
  try {
    g.remove?.();
  } catch { /* already gone */ }
  g.remove = undefined;
  // This one taking or giving up the right click menu changes whether the plugin's profile or
  // header patches show.
  const others = cascade ? secondaries(patch, target, g.owner) : [];
  if (!g.navIds.size) {
    byTarget.delete(target);
    if (!byTarget.size) targetGroups.delete(patch);
    for (const o of others) syncTarget(o, target, false);
    return;
  }
  for (const o of others) syncTarget(o, target, false);
  if (shadowed(patch, target, g)) return;
  try {
    g.remove = addTargetMenuPatch(patch, target, g.navIds, g.owner);
  } catch (e) {
    phoenix.log.error(`[${g.owner}] ${target} menu patch failed to register:`, String(e));
  }
}

export function addContextMenuPatch(navId: string | string[], patch: NavContextMenuPatchCallback) {
  const touched = new Set<Target>();
  for (const id of Array.isArray(navId) ? navId : [navId]) {
    let set = patches.get(id);
    if (!set) patches.set(id, (set = new Set()));
    if (set.has(patch)) continue;
    set.add(patch);
    const target = NAV_TARGETS[id];
    if (id === "message") {
      try {
        live.set(patch, addMessageMenuPatch(patch, ownerName));
      } catch (e) {
        phoenix.log.error(`[${ownerName}] message menu patch failed to register:`, String(e));
      }
    } else if (SURFACE_NAVS[id]) {
      let byNav = surfaceLive.get(patch);
      if (!byNav) surfaceLive.set(patch, (byNav = new Map()));
      byNav.set(id, addSurfaceMenuPatch(patch, id, ownerName));
    } else if (target) {
      let byTarget = targetGroups.get(patch);
      if (!byTarget) targetGroups.set(patch, (byTarget = new Map()));
      let g = byTarget.get(target);
      if (!g) byTarget.set(target, (g = { navIds: new Set(), owner: ownerName }));
      g.navIds.add(id);
      touched.add(target);
    } else if (UNHOOKED_NAVS.has(id)) {
      warnOnce(`the "${id}" menu is not hooked on desktop yet; its rows are not shown`);
    } else {
      warnOnce(`the "${id}" menu has no Phoenix equivalent; only the message, image, link, person, channel and server menus are`);
    }
  }
  for (const target of touched) queueSync(patch, target);
}

// A plugin's contextMenus add one navId at a time; its rows on a menu register once, after the
// last of them.
const pendingSyncs = new Map<NavContextMenuPatchCallback, Set<Target>>();
let syncQueued = false;
function queueSync(patch: NavContextMenuPatchCallback, target: Target) {
  let set = pendingSyncs.get(patch);
  if (!set) pendingSyncs.set(patch, (set = new Set()));
  set.add(target);
  if (syncQueued) return;
  syncQueued = true;
  void Promise.resolve().then(() => {
    syncQueued = false;
    const due = [...pendingSyncs];
    pendingSyncs.clear();
    for (const [p, targets] of due) for (const t of targets) syncTarget(p, t);
  });
}

export function removeContextMenuPatch(navId: string | string[], patch: NavContextMenuPatchCallback): boolean {
  let removed = false;
  const touched = new Set<Target>();
  for (const id of Array.isArray(navId) ? navId : [navId]) {
    removed = patches.get(id)?.delete(patch) || removed;
    const target = NAV_TARGETS[id];
    if (id === "message") {
      live.get(patch)?.();
      live.delete(patch);
    } else if (SURFACE_NAVS[id]) {
      const byNav = surfaceLive.get(patch);
      byNav?.get(id)?.();
      byNav?.delete(id);
      if (byNav && !byNav.size) surfaceLive.delete(patch);
    } else if (target) {
      const g = targetGroups.get(patch)?.get(target);
      if (g?.navIds.delete(id)) touched.add(target);
    }
  }
  // Removing is at once: a plugin being stopped must not leave rows behind.
  for (const target of touched) {
    pendingSyncs.get(patch)?.delete(target);
    syncTarget(patch, target);
  }
  return removed;
}

export function addGlobalContextMenuPatch(_patch: NavContextMenuPatchCallback) {
  warnOnce("global context menu patches have no Phoenix equivalent");
}
export function removeGlobalContextMenuPatch(_patch: NavContextMenuPatchCallback) {
  return false;
}

/** A menu the plugin opens itself: its rows as a choice list. */
function openContextMenu(_event: unknown, render: (props?: unknown) => unknown) {
  let rows: Row[] = [];
  const host = new HookHost(() => {});
  try {
    const tree = host.render(() => resolve(createElement(render as never, { onClose() {} }), host));
    rows = rowsOf(tree, ownerName).filter((r) => r.action || r.sub.length);
  } catch (e) {
    warnOnce("a context menu failed to render", e);
  } finally {
    host.dispose();
  }
  const flat: Row[] = [];
  for (const r of rows) {
    if (r.action) flat.push(r);
    for (const s of r.sub) {
      if (!s.action) continue;
      const both = `${r.label}: ${s.label}`;
      flat.push({ ...s, label: both.length <= LABEL_MAX ? both : s.label });
    }
  }
  if (!flat.length) return;
  void phoenix.ui.choose({ options: flat.map((r) => ({ label: r.label, danger: r.danger })) }).then((i) => {
    if (i >= 0) press(flat[i], ownerName);
  });
}

export const ContextMenuApi = {
  openContextMenu,
  openContextMenuLazy: (event: unknown, load: () => Promise<(props?: unknown) => unknown>) => {
    void load().then((render) => openContextMenu(event, render));
  },
  closeContextMenu() {},
};

/** Every menu item element in a resolved tree, for code that inspects one. */
export function menuItems(tree: unknown): El[] {
  const out: El[] = [];
  walk(tree, (el) => {
    const name = markerName(el.type);
    if (name && ITEM_MARKERS.has(name)) out.push(el);
  });
  return out;
}
