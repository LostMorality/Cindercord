// SPDX-License-Identifier: GPL-3.0-or-later
// Equicord's context menu API (PORT-PLAN 2.1 #4). Discord's menus are React trees that plugins
// patch by pushing Menu.MenuItem elements into a group; Phoenix has a native message menu that
// takes rows through phoenix.ui.addMessageAction. So a "message" menu patch is run against a
// stand-in of Discord's message menu (its groups and the ids plugins look for: copy-text, reply,
// copy-native-link, ...) and every row it adds becomes a Phoenix message action:
//   - at registration, the patch runs once on a sample message to learn its rows (labels);
//   - visible(ctx) runs it again on the real message and checks the row is still there;
//   - onPress(ctx) runs it again and calls that row's `action`;
//   - rows the sample did not show (a "Remove" that only appears once something was added) go
//     under one row named after the plugin, which runs the only one or offers a choice.
// Submenus become Phoenix submenus. Menus other than "message" have no Phoenix surface and are
// logged once. ContextMenuApi.openContextMenu (a menu a plugin opens itself) becomes a
// phoenix.ui.choose list of the rows.

import { createElement } from "./react";
import { HookHost, LABEL_MAX, claimActionLabel, fitLabel, isEl, primeAccessories, marker, markerName, resolve, shortLabel, toText, walk, warnOnce, type El } from "./render";
import { fromContext, sampleMessage, type MessageModel } from "./message";
import { channelOf, noteContext } from "./stores";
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

/** Runs a menu patch on a fresh menu and returns the rows it added. Hooks run, effects don't stay. */
function runPatch(patch: NavContextMenuPatchCallback, props: Record<string, unknown>, pluginName: string): Row[] {
  const children = messageMenuBaseline();
  const host = new HookHost(() => {});
  try {
    host.render(() =>
      host.component("menu-patch", () => {
        patch(children, props);
        return null;
      }),
    );
  } catch (e) {
    warnOnce(`${pluginName}: a message menu patch failed`, e);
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
function menuProps(message: MessageModel): Record<string, unknown> {
  const guildId = typeof message.guild_id === "string" ? message.guild_id : undefined;
  const channel = channelOf(message.channel_id, guildId);
  const url = /https?:\/\/[^\s<>)]+/.exec(message.content)?.[0];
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

function press(row: Row | undefined, pluginName: string) {
  if (!row?.action) {
    phoenix.ui.toast("That option is not available for this message");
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

/** Registers a "message" menu patch as Phoenix message actions. Returns the remover. */
export function addMessageMenuPatch(patch: NavContextMenuPatchCallback, pluginName: string): () => void {
  const rowsFor = (ctx: Phoenix.MessageContext) => runPatch(patch, menuProps(ctxMessage(ctx)), pluginName);
  const probe = runPatch(patch, menuProps(sampleMessage(state.selectedChannelId ?? "0")), pluginName);
  const removers: Array<() => void> = [];
  const seen = new Set<string>();
  for (const row of probe) {
    if (seen.has(row.key)) continue;
    seen.add(row.key);
    if (!claimActionLabel(pluginName, row.label)) continue;
    const key = row.key;
    const options: Parameters<Phoenix.Ui["addMessageAction"]>[0] = {
      label: row.label,
      danger: row.danger,
      visible: (ctx) => !!findRow(rowsFor(ctx), [key]),
    };
    if (row.sub.length) {
      options.children = row.sub.map((child) => ({
        label: child.label,
        danger: child.danger,
        onPress: (ctx: Phoenix.MessageContext) => (primeAccessories(ctx), press(findRow(rowsFor(ctx), [key, child.key]), pluginName)),
      }));
    } else {
      options.onPress = (ctx) => (primeAccessories(ctx), press(findRow(rowsFor(ctx), [key]), pluginName));
    }
    removers.push(phoenix.ui.addMessageAction(options));
  }
  // Rows the sample did not show (all of them, when the patch looks for something the sample
  // lacks): one row named after the plugin, shown where the patch adds such rows, that runs the
  // only one or offers a choice.
  const unseen = (ctx: Phoenix.MessageContext) => rowsFor(ctx).filter((r) => !seen.has(r.key));
  removers.push(
    phoenix.ui.addMessageAction({
      label: shortLabel(pluginName, pluginName),
      visible: (ctx) => unseen(ctx).length > 0,
      onPress: (ctx) => {
        primeAccessories(ctx);
        const rows = unseen(ctx).filter((r) => r.action);
        if (rows.length === 1) return press(rows[0], pluginName);
        if (!rows.length) return press(undefined, pluginName);
        void phoenix.ui.choose({ title: pluginName, options: rows.map((r) => r.label) }).then((i) => {
          if (i >= 0) press(rows[i], pluginName);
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

// addContextMenuPatch keeps Equicord's registry; the runtime turns "message" patches into rows.
const patches = new Map<string, Set<NavContextMenuPatchCallback>>();
const live = new Map<NavContextMenuPatchCallback, () => void>();
let ownerName = "Plugin";

export function setMenuOwner(name: string) {
  ownerName = name || ownerName;
}

export function addContextMenuPatch(navId: string | string[], patch: NavContextMenuPatchCallback) {
  for (const id of Array.isArray(navId) ? navId : [navId]) {
    let set = patches.get(id);
    if (!set) patches.set(id, (set = new Set()));
    if (set.has(patch)) continue;
    set.add(patch);
    if (id === "message") {
      try {
        live.set(patch, addMessageMenuPatch(patch, ownerName));
      } catch (e) {
        phoenix.log.error(`[${ownerName}] message menu patch failed to register:`, String(e));
      }
    } else {
      warnOnce(`the "${id}" menu has no Phoenix equivalent; only the message menu is supported`);
    }
  }
}

export function removeContextMenuPatch(navId: string | string[], patch: NavContextMenuPatchCallback): boolean {
  let removed = false;
  for (const id of Array.isArray(navId) ? navId : [navId]) {
    removed = patches.get(id)?.delete(patch) || removed;
    if (id === "message") {
      live.get(patch)?.();
      live.delete(patch);
    }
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
