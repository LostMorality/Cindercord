// SPDX-License-Identifier: GPL-3.0-or-later
// Equicord's UI APIs on Phoenix's plugin UI (PORT-PLAN 2.1 #4, #5, #7, #10, #17):
//   messagePopoverButton / addMessagePopoverButton  -> phoenix.ui.addMessageAction
//   chatBarButton / addChatBarButton                -> phoenix.ui.addComposerButton (SVG icon)
//   renderMessageAccessory / addMessageAccessory    -> phoenix.ui.addMessageAccessory (text)
//   renderMessageDecoration / addMessageDecoration  -> phoenix.ui.addMessageHeaderDecoration
//   renderMemberListDecorator / addMemberListDecorator -> phoenix.ui.addMemberDecoration
//   headerBarButton / addHeaderBarButton            -> phoenix.ui.addHeaderButton
//   userAreaButton / addUserAreaButton              -> phoenix.ui.addAccountButton
// React output goes through render.ts: components render inside a HookHost that keeps their
// hooks per message (or per button), and a setState draws that message (or button) again.

import { createElement } from "./react";
import { HookHost, addAccessoryPrimer, claimActionLabel, find, primeAccessories, resetActionLabels, firstSvg, iconSvg, isEl, marker, markerName, resolve, shortLabel, toRendered, toText, warnOnce, type El } from "./render";
import { fromContext, sampleMessage, toUser, type MessageModel } from "./message";
import { ChannelStore, GuildMemberStore, MessageStore, channelOf, noteContext, UserStore } from "./stores";
import { state } from "./state";

type Props = Record<string, unknown>;
type Fn = (...a: unknown[]) => unknown;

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

function report(owner: string, what: string, e: unknown) {
  try {
    phoenix.log.error(`[${owner}] ${what}:`, e instanceof Error ? `${e.name}: ${e.message}` : String(e));
  } catch { /* phoenix not ready */ }
}

function callSafely(owner: string, what: string, fn: unknown, ...args: unknown[]) {
  if (typeof fn !== "function") return;
  try {
    const r = (fn as Fn)(...args);
    if (r && typeof (r as Promise<unknown>).then === "function") (r as Promise<unknown>).then(undefined, (e) => report(owner, what, e));
  } catch (e) {
    report(owner, what, e);
  }
}

const removers: Array<() => void> = [];
function keep(r: (() => void) | undefined): () => void {
  if (!r) return () => {};
  removers.push(r);
  return () => {
    const at = removers.indexOf(r);
    if (at >= 0) removers.splice(at, 1);
    try {
      r();
    } catch { /* already gone */ }
  };
}
/** Removes everything this file registered (the plugin is being turned off). */
export function removeAllUi() {
  resetActionLabels();
  for (const r of removers.splice(0)) {
    try {
      r();
    } catch { /* already gone */ }
  }
}

let owner = "Plugin";
export function setUiOwner(name: string) {
  owner = name || owner;
}

// ---------------------------------------------------------------------------------------------
// Message popover buttons -> message menu rows

export interface MessagePopoverButtonItem {
  label?: unknown;
  icon?: unknown;
  message?: unknown;
  channel?: unknown;
  onClick?: (e?: unknown) => unknown;
  onContextMenu?: (e?: unknown) => unknown;
  [k: string]: unknown;
}
export type MessagePopoverButtonFactory = (message: MessageModel) => MessagePopoverButtonItem | null;

const popovers = new Map<string, () => void>();

export function addMessagePopoverButton(id: string, render: MessagePopoverButtonFactory, icon?: unknown) {
  removeMessagePopoverButton(id);
  addHoverBarButton(id, render, icon);
  const item = (ctx: Phoenix.MessageContext) => {
    noteContext(ctx);
    try {
      return render(fromContext(ctx));
    } catch (e) {
      warnOnce(`${id}: a message button failed`, e);
      return null;
    }
  };
  let probe: MessagePopoverButtonItem | null = null;
  try {
    probe = render(sampleMessage(state.selectedChannelId ?? "0"));
  } catch { /* the label falls back to the plugin's name */ }
  const textOf = (raw: unknown) => (typeof raw === "string" ? raw : isEl(raw) ? toText(resolve(raw)) : "");
  const rawText = textOf(probe?.label);
  const label = shortLabel(rawText, id, 21);
  // "Do X (Left Click) / Do Y (Right Click)": both halves become a submenu when both handlers exist.
  const halves = rawText.split(" / ");
  const options: Parameters<Phoenix.Ui["addMessageAction"]>[0] = {
    label,
    visible: (ctx) => !!item(ctx),
  };
  if (halves.length === 2 && typeof probe?.onContextMenu === "function") {
    const rows = halves.map((half) => shortLabel(half, label, 21));
    // The rows keep the names they were made with, but a setting can swap which click does
    // what: each press finds its name in the label as it reads now.
    const press = (row: number) => (ctx: Phoenix.MessageContext) => {
      primeAccessories(ctx);
      const b = item(ctx);
      const now = textOf(b?.label).split(" / ").map((half) => shortLabel(half, label, 21));
      const at = now.length === 2 && now.includes(rows[row]) ? now.indexOf(rows[row]) : row;
      callSafely(id, "message button", at === 0 ? b?.onClick : b?.onContextMenu, fakeEvent());
    };
    options.children = [
      { label: rows[0], onPress: press(0) },
      { label: rows[1], onPress: press(1) },
    ];
  } else {
    // The same action already sits in this plugin's message menu rows: one row is enough.
    if (!claimActionLabel(id, label)) return;
    options.onPress = (ctx) => {
      primeAccessories(ctx);
      const b = item(ctx);
      if (!b) return phoenix.ui.toast("Not available for this message");
      callSafely(id, "message button", b.onClick, fakeEvent());
    };
  }
  popovers.set(id, keep(phoenix.ui.addMessageAction(options)));
}

export function removeMessagePopoverButton(id: string) {
  popovers.get(id)?.();
  popovers.delete(id);
  hoverButtons.get(id)?.();
  hoverButtons.delete(id);
}

const hoverButtons = new Map<string, () => void>();

/** The same button in the bar over the hovered message, where Equicord draws it. The message
 *  menu row stays: the bar is only hooked on some builds. */
function addHoverBarButton(id: string, render: MessagePopoverButtonFactory, icon?: unknown) {
  const ui = phoenix.ui as Partial<Phoenix.Ui>;
  if (typeof ui.addHoverBarButton !== "function") return;
  const item = (ctx: Phoenix.MessageContext) => {
    noteContext(ctx);
    try {
      return render(fromContext(ctx));
    } catch (e) {
      warnOnce(`${id}: a message button failed`, e);
      return null;
    }
  };
  let probe: MessagePopoverButtonItem | null = null;
  try {
    probe = render(sampleMessage(state.selectedChannelId ?? "0"));
  } catch { /* the tooltip falls back to the button's id */ }
  const rawLabel = probe?.label;
  const tooltip = (typeof rawLabel === "string" ? rawLabel : isEl(rawLabel) ? toText(resolve(rawLabel)) : "") || id;
  const svg = iconSvg(probe?.icon ?? icon);
  const remove = ui.addHoverBarButton({
    icon: svg?.svg,
    tooltip,
    danger: !!probe?.dangerous,
    shouldShow: (ctx) => item(ctx) != null,
    onClick: (ctx) => {
      primeAccessories(ctx);
      const b = item(ctx);
      if (!b) return;
      callSafely(id, "message button", b.onClick, fakeEvent());
    },
  });
  hoverButtons.set(id, keep(remove));
}

// ---------------------------------------------------------------------------------------------
// Chat bar buttons -> composer buttons

export interface ChatBarButtonProps {
  children?: unknown;
  tooltip?: unknown;
  onClick?: (e?: unknown) => unknown;
  onContextMenu?: (e?: unknown) => unknown;
  buttonProps?: Props;
}
export const ChatBarButton = marker<ChatBarButtonProps>("ChatBarButton");
export type ChatBarButtonFactory = (props: Props) => unknown;

const CHAT_TYPE = {
  analyticsName: "normal",
  attachments: true,
  autocomplete: { addReactionShortcut: true, forceChatLayer: false, reactions: true },
  commands: { enabled: true },
  drafts: { type: 0, commandType: 3, autoSave: true },
  emojis: { button: true },
  gifs: { button: true, allowSending: true },
  gifts: { button: true },
  permissions: { requireSendMessages: true },
  showThreadPromptOnReply: true,
  stickers: { button: true, allowSending: true, autoSuggest: true },
  users: { allowMentioning: true },
  submit: { button: false, ignorePreference: false, disableEnterToSubmit: false, clearOnSubmit: true, useDisabledStylesOnSubmit: false },
  uploadLongMessages: true,
  upsellLongMessages: { iconOnly: false },
  showCharacterCount: true,
  sedReplace: true,
};

const chatButtons = new Map<string, () => void>();
const DEFAULT_COMPOSER_ICON =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24"><path fill="currentColor" d="M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20Zm1 15h-2v-6h2v6Zm0-8h-2V7h2v2Z"/></svg>';

export function addChatBarButton(id: string, render: ChatBarButtonFactory, icon?: unknown) {
  removeChatBarButton(id);
  let button: Phoenix.ButtonRemover | undefined;
  let lastKey = "";
  const host = new HookHost(() => refresh());
  const draw = (channelId: string | null): El | undefined => {
    const props = { channel: channelOf(channelId), disabled: false, isEmpty: true, type: CHAT_TYPE, isMainChat: true, isAnyChat: true };
    try {
      const tree = host.render(() => resolve(createElement(render as never, props), host, `chat:${id}`));
      return find(tree, (el) => markerName(el.type) === "ChatBarButton");
    } catch (e) {
      warnOnce(`${id}: the chat bar button failed to render`, e);
      return undefined;
    }
  };
  const look = (el: El) => {
    const p = el.props as ChatBarButtonProps;
    const svg = firstSvg(p.children) ?? iconSvg(icon);
    return {
      icon: svg?.svg || DEFAULT_COMPOSER_ICON,
      label: shortLabel(p.tooltip, id, 21),
      tint: svg?.tint,
    };
  };
  function refresh() {
    const el = draw(state.selectedChannelId);
    if (!el) {
      if (button) {
        try {
          button();
        } catch { /* gone */ }
        button = undefined;
        lastKey = "";
      }
      return;
    }
    const l = look(el);
    const key = `${l.icon}|${l.label}|${l.tint}`;
    if (!button) {
      button = phoenix.ui.addComposerButton({
        icon: l.icon,
        label: l.label,
        ...(l.tint !== undefined ? { tint: l.tint } : {}),
        onPress: (ctx) => {
          noteContext(ctx);
          const now = draw(ctx?.channelId ?? state.selectedChannelId);
          callSafely(id, "chat bar button", (now?.props as ChatBarButtonProps | undefined)?.onClick, fakeEvent());
          // What the click changed (a toggle) shows on the next draw.
          host.invalidate();
        },
      });
      lastKey = key;
    } else if (key !== lastKey) {
      lastKey = key;
      button.update({ icon: l.icon, label: l.label, tint: l.tint ?? null });
    }
  }
  refresh();
  chatButtons.set(
    id,
    keep(() => {
      host.dispose();
      if (button) button();
      button = undefined;
    }),
  );
}

export function removeChatBarButton(id: string) {
  chatButtons.get(id)?.();
  chatButtons.delete(id);
}

export function addChatBarButtonWrapper() {
  warnOnce("chat bar button wrappers have no Phoenix equivalent");
}
export function removeChatBarButtonWrapper() {}

// ---------------------------------------------------------------------------------------------
// Message accessories -> a line under the message

const MAX_HOSTS = 300;

/** Hook hosts per key, oldest dropped first. */
class Hosts {
  private map = new Map<string, HookHost>();
  constructor(private readonly onChange: (key: string) => void) {}
  has(key: string): boolean {
    return this.map.has(key);
  }
  get(key: string): HookHost {
    let h = this.map.get(key);
    if (h) {
      this.map.delete(key);
      this.map.set(key, h);
      return h;
    }
    h = new HookHost(() => this.onChange(key));
    this.map.set(key, h);
    while (this.map.size > MAX_HOSTS) {
      const [oldest, host] = this.map.entries().next().value as [string, HookHost];
      this.map.delete(oldest);
      host.dispose();
    }
    return h;
  }
  dispose() {
    for (const h of this.map.values()) h.dispose();
    this.map.clear();
  }
}

const accessories = new Map<string, () => void>();
const accessoryRemovers = new Set<Phoenix.Remover>();

/** Draws a message's accessories again (MessageUpdater's updateMessage re-renders the message). */
export function redrawMessage(messageId: string) {
  for (const r of accessoryRemovers) {
    try {
      r.update?.(messageId);
    } catch { /* removed meanwhile */ }
  }
}

export function addMessageAccessory(id: string, render: (props: Props) => unknown, _position?: number) {
  removeMessageAccessory(id);
  let remover: Phoenix.Remover | undefined;
  const hosts = new Hosts((messageId) => remover?.update?.(messageId));
  const draw = (ctx: Phoenix.MessageContext) => {
    noteContext(ctx);
    const message = fromContext(ctx);
    const channel = channelOf(message.channel_id);
    const host = hosts.get(ctx.messageId);
    return host.render(() =>
      resolve(host.component(`acc:${id}`, () => render({ message, channel, id: message.id, compact: false, isMessageInbox: false })), host, `acc:${id}`),
    );
  };
  remover = phoenix.ui.addMessageAccessory({
    render(ctx) {
      try {
        return toRendered(draw(ctx)) as Phoenix.Rendered;
      } catch (e) {
        warnOnce(`${id}: a message accessory failed`, e);
        return null;
      }
    },
  });
  const r = remover;
  accessoryRemovers.add(r);
  const unprime = addAccessoryPrimer((ctx) => {
    if (!hosts.has(ctx.messageId)) draw(ctx);
  });
  accessories.set(
    id,
    keep(() => {
      accessoryRemovers.delete(r);
      unprime();
      hosts.dispose();
      r();
    }),
  );
}

export function removeMessageAccessory(id: string) {
  accessories.get(id)?.();
  accessories.delete(id);
}

// ---------------------------------------------------------------------------------------------
// Message decorations -> icons or text after the author's name

const decorations = new Map<string, () => void>();

/** The newest cached message `userId` sent in `channelId`. */
function latestBy(channelId: string, userId: string): MessageModel | undefined {
  const list = MessageStore.getMessages(channelId).toArray();
  for (let i = list.length - 1; i >= 0; i--) {
    if (list[i]?.author?.id === userId) return list[i];
  }
  return undefined;
}

export function addMessageDecoration(id: string, render: (props: Props) => unknown) {
  removeMessageDecoration(id);
  const add = phoenix.ui.addMessageHeaderDecoration;
  if (typeof add !== "function") {
    warnOnce("message decorations need a newer Phoenix");
    return;
  }
  let remover: Phoenix.Remover | undefined;
  const hosts = new Hosts((userId) => remover?.update?.(userId));
  remover = add({
    render({ userId }) {
      const raw = UserStore.getUser(userId) ?? { id: userId, username: "" };
      const author = toUser(raw)!;
      const channelId = state.selectedChannelId ?? "0";
      const channel = channelOf(channelId, state.selectedGuildId);
      // Phoenix asks once per author, not per message: the author's latest message in the open
      // channel stands for theirs, or a blank one when none is cached.
      const message = latestBy(channelId, userId) ?? { ...sampleMessage(channelId), author, content: "", id: "0" };
      const guildId = typeof channel.guild_id === "string" ? channel.guild_id : undefined;
      // getNick reads only what is cached (getMember would start caching every member).
      const nick = guildId ? GuildMemberStore.getNick(guildId, userId) : undefined;
      const props = {
        author: { nick: nick ?? author.globalName ?? author.username, colorString: undefined, iconRoleId: undefined },
        message,
        channel,
        compact: false,
        decorations: [null, []],
      };
      const host = hosts.get(userId);
      try {
        const tree = host.render(() => resolve(host.component(`dec:${id}`, () => render(props)), host, `dec:${id}`));
        return toRendered(tree, { icons: true }) as Phoenix.Rendered;
      } catch (e) {
        warnOnce(`${id}: a message decoration failed`, e);
        return null;
      }
    },
  });
  const r = remover;
  decorations.set(
    id,
    keep(() => {
      hosts.dispose();
      r();
    }),
  );
}

export function removeMessageDecoration(id: string) {
  decorations.get(id)?.();
  decorations.delete(id);
}

// ---------------------------------------------------------------------------------------------
// Member list decorators -> icons or text after a name in the member and DM lists

const decorators = new Map<string, () => void>();

export function addMemberListDecorator(id: string, render: (props: Props) => unknown, onlyIn?: "guilds" | "dms") {
  removeMemberListDecorator(id);
  const add = phoenix.ui.addMemberDecoration;
  if (typeof add !== "function") {
    warnOnce("member list decorations need a newer Phoenix");
    return;
  }
  let remover: Phoenix.Remover | undefined;
  const hosts = new Hosts((userId) => remover?.update?.(userId));
  remover = add({
    render({ userId }) {
      const user = toUser(UserStore.getUser(userId) ?? { id: userId, username: "" })!;
      // Phoenix draws one decoration for both lists; a known DM with the user makes it "dm".
      const dmId = ChannelStore.getDMFromUserId(userId);
      const type = dmId ? "dm" : "guild";
      if ((onlyIn === "guilds" && type !== "guild") || (onlyIn === "dms" && type !== "dm")) return null;
      const props = { user, type, channel: dmId ? ChannelStore.getChannel(dmId) : undefined, isOwner: false };
      const host = hosts.get(userId);
      try {
        const tree = host.render(() => resolve(host.component(`mem:${id}`, () => render(props)), host, `mem:${id}`));
        return toRendered(tree, { icons: true }) as Phoenix.Rendered;
      } catch (e) {
        warnOnce(`${id}: a member list decoration failed`, e);
        return null;
      }
    },
  });
  const r = remover;
  decorators.set(
    id,
    keep(() => {
      hosts.dispose();
      r();
    }),
  );
}

export function removeMemberListDecorator(id: string) {
  decorators.get(id)?.();
  decorators.delete(id);
}

// ---------------------------------------------------------------------------------------------
// Profile sections (Equicord's ProfileSectionsAPI) -> phoenix.ui.addProfileSection

const profileSections = new Map<string, () => void>();

export function addProfileSection(id: string, render: (props: { userId: string; isSideBar: boolean }) => unknown, priority = 0) {
  removeProfileSection(id);
  const mobile = phoenix.platform === "android" || phoenix.platform === "ios";
  // Desktop Phoenix draws no profile sections; its profile tabs open from a message's menu as a
  // page about the author, so the section's text goes there.
  const addTab = phoenix.ui.addProfileTab;
  const addSection = phoenix.ui.addProfileSection;
  if (mobile ? typeof addSection !== "function" : typeof addTab !== "function") {
    warnOnce("profile sections need a newer Phoenix");
    return;
  }
  let remover: Phoenix.Remover | undefined;
  const hosts = new Hosts((userId) => remover?.update?.(userId));
  const draw = (userId: string) => {
    const host = hosts.get(userId);
    return host.render(() => resolve(host.component(`prof:${id}`, () => render({ userId, isSideBar: false })), host, `prof:${id}`));
  };
  const title = shortLabel(id.replace(/([a-z])([A-Z])/g, "$1 $2"), "Plugin");
  if (mobile) {
    remover = addSection!({
      title,
      priority,
      render({ userId }) {
        if (!userId) return null;
        try {
          return toRendered(draw(userId), { icons: true }) as Phoenix.Rendered;
        } catch (e) {
          warnOnce(`${id}: a profile section failed`, e);
          return null;
        }
      },
    });
  } else {
    remover = addTab!({
      title,
      priority,
      render({ userId }) {
        if (!userId) return [];
        try {
          const text = toText(draw(userId)).trim();
          return [{ type: "text", text: text || "Nothing to show for this user yet." }];
        } catch (e) {
          warnOnce(`${id}: a profile section failed`, e);
          return [{ type: "text", text: "This section could not be drawn." }];
        }
      },
    });
  }
  const r = remover;
  profileSections.set(
    id,
    keep(() => {
      hosts.dispose();
      r();
    }),
  );
}

export function removeProfileSection(id: string) {
  profileSections.get(id)?.();
  profileSections.delete(id);
}

export function renderProfileSections(_props: { userId: string; isSideBar: boolean }) {
  return null;
}

// ---------------------------------------------------------------------------------------------
// Header bar and user area buttons

export const HeaderBarButton = marker("HeaderBarButton");
export const ChannelToolbarButton = marker("ChannelToolbarButton");
export const UserAreaButton = marker("UserAreaButton");

const headerButtons = new Map<string, () => void>();

function renderButtonEl(render: Fn, props: Props, names: string[]): El | undefined {
  try {
    const tree = resolve(createElement(render as never, props), null);
    return find(tree, (el) => names.includes(markerName(el.type) ?? ""));
  } catch (e) {
    warnOnce("a header button failed to render", e);
    return undefined;
  }
}

// Equicord's header bar is the title bar, apart from the channel toolbar.
function headerIcon(el: El): string {
  const fallback = "res://ic_mana_puzzle_piece_plus";
  try {
    const svg = firstSvg(el.props.icon ? resolve(el.props.icon) : undefined) ?? iconSvg(el.props.icon);
    return svg?.svg || fallback;
  } catch (e) {
    warnOnce("a header button's icon failed to render", e);
    return fallback;
  }
}

function addToolbarButton(place: "titleBar" | "channel", key: string, id: string, render: Fn, priority: number) {
  headerButtons.get(key)?.();
  headerButtons.delete(key);
  const el = renderButtonEl(render, {}, ["HeaderBarButton", "ChannelToolbarButton"]);
  if (!el) return;
  const labelOf = (e: El | null | undefined) => shortLabel(e?.props.tooltip ?? e?.props["aria-label"], id, 21);
  let label = labelOf(el);
  let icon = headerIcon(el);
  const r = phoenix.ui.addHeaderButton({
    icon,
    place,
    label,
    priority,
    onPress: (ctx) => {
      noteContext(ctx);
      const now = renderButtonEl(render, {}, ["HeaderBarButton", "ChannelToolbarButton"]);
      callSafely(id, "header button", now?.props.onClick, fakeEvent());
      // A toggle's tooltip and icon say what the next press does.
      const after = renderButtonEl(render, {}, ["HeaderBarButton", "ChannelToolbarButton"]);
      const next = labelOf(after);
      const drawn = after ? headerIcon(after) : icon;
      if (next !== label || drawn !== icon) {
        label = next;
        icon = drawn;
        try {
          r.update?.({ label, icon });
        } catch { /* removed meanwhile */ }
      }
    },
  });
  headerButtons.set(key, keep(r));
}

export function addHeaderBarButton(id: string, render: Fn, priority = 0) {
  addToolbarButton("titleBar", `header:${id}`, id, render, priority);
}
export function removeHeaderBarButton(id: string) {
  headerButtons.get(`header:${id}`)?.();
  headerButtons.delete(`header:${id}`);
}
export function addChannelToolbarButton(id: string, render: Fn, priority = 0) {
  addToolbarButton("channel", `toolbar:${id}`, id, render, priority);
}
export function removeChannelToolbarButton(id: string) {
  headerButtons.get(`toolbar:${id}`)?.();
  headerButtons.delete(`toolbar:${id}`);
}

const userAreaButtons = new Map<string, () => void>();

export function addUserAreaButton(id: string, render: Fn, priority = 0, icon?: unknown) {
  removeUserAreaButton(id);
  const props = { hideTooltips: false, iconForeground: undefined };
  const el = renderButtonEl(render, props, ["UserAreaButton"]);
  if (!el) return;
  const svg = firstSvg(el.props.icon ? resolve(el.props.icon) : undefined) ?? iconSvg(icon);
  const r = phoenix.ui.addAccountButton({
    icon: svg?.svg || DEFAULT_COMPOSER_ICON,
    label: shortLabel(el.props.tooltipText ?? el.props["aria-label"], id, 21),
    priority,
    ...(svg?.tint !== undefined ? { tint: svg.tint } : {}),
    onPress: () => {
      const now = renderButtonEl(render, props, ["UserAreaButton"]);
      callSafely(id, "account button", now?.props.onClick, fakeEvent());
    },
  });
  userAreaButtons.set(id, keep(r));
}
export function removeUserAreaButton(id: string) {
  userAreaButtons.get(id)?.();
  userAreaButtons.delete(id);
}

// ---------------------------------------------------------------------------------------------
// Server list elements: Phoenix has one kind, a labelled button under Home.

export const enum ServerListRenderPosition {
  Above,
  In,
}
const serverList = new Map<unknown, () => void>();
export function addServerListElement(_position: ServerListRenderPosition, render: Fn) {
  const add = phoenix.ui.addServerListButton;
  if (typeof add !== "function") {
    warnOnce("server list elements need a newer Phoenix");
    return;
  }
  let el: El | undefined;
  try {
    const tree = resolve(createElement(render as never, {}), null);
    el = find(tree, (e) => typeof e.props.onClick === "function");
    const label = shortLabel(el?.props["aria-label"] ?? el?.props.tooltip ?? toText(tree), owner, 21);
    if (!el) {
      warnOnce("a server list element has nothing to press; Phoenix only shows buttons there");
      return;
    }
    const r = add({ label, onPress: () => callSafely(owner, "server list button", el!.props.onClick, fakeEvent()) });
    serverList.set(render, keep(r));
  } catch (e) {
    warnOnce("a server list element failed to render", e);
  }
}
export function removeServerListElement(_position: ServerListRenderPosition, render: Fn) {
  serverList.get(render)?.();
  serverList.delete(render);
}
