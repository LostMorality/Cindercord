// SPDX-License-Identifier: GPL-3.0-or-later
// @api/Badges (PORT-PLAN 2.1 #15): profile badges a plugin adds are merged into Discord's
// GET /users/:id/profile replies, the way the bundled global-badges plugin does it. An image
// badge goes in as `icon: "phx_u_<hex of its URL>"`, which Desktop Phoenix draws from the real
// URL. Badges drawn by a React component (no image) and click handlers have no surface.

export const enum BadgePosition {
  START,
  END,
}
export enum BadgeRarity {
  COMMON = 1,
  RARE = 2,
  EPIC = 3,
  MYTHIC = 5,
}

export interface BadgeUserArgs {
  userId: string;
  guildId?: string;
}

export interface ProfileBadge {
  id?: string;
  description?: string;
  component?: unknown;
  iconSrc?: string;
  link?: string;
  onClick?(event: unknown, props: unknown): void;
  shouldShow?(userInfo: BadgeUserArgs): boolean;
  position?: BadgePosition;
  key?: string;
  getBadges?(userInfo: BadgeUserArgs): ProfileBadge[];
  [k: string]: unknown;
}

const badges = new Set<ProfileBadge>();
let hook: Phoenix.Remover | undefined;
let warnedComponent = false;

function utf8Hex(s: string): string {
  let out = "";
  for (const ch of s) {
    let c = ch.codePointAt(0)!;
    const bytes: number[] = [];
    if (c < 0x80) bytes.push(c);
    else if (c < 0x800) bytes.push(0xc0 | (c >> 6), 0x80 | (c & 63));
    else if (c < 0x10000) bytes.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
    else bytes.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
    for (const b of bytes) out += b.toString(16).padStart(2, "0");
    c = 0;
  }
  return out;
}

/** A badge as Discord's profile reply carries one, or null when it has no image to show. */
export function toDiscordBadge(b: ProfileBadge, index: number): Record<string, unknown> | null {
  const src = typeof b.iconSrc === "string" ? b.iconSrc : "";
  if (!/^https:\/\//.test(src)) {
    if (b.component && !warnedComponent) {
      warnedComponent = true;
      phoenix.log.warn("[badges] a badge drawn by a component has no image; Phoenix shows only image badges");
    }
    return null;
  }
  return {
    id: String(b.id ?? b.key ?? `phx-badge-${index}`),
    description: String(b.description ?? b.name ?? ""),
    icon: `phx_u_${utf8Hex(src)}`,
    ...(typeof b.link === "string" ? { link: b.link } : {}),
  };
}

/** The badges registered for this user, expanded and filtered as Equicord does. */
export function badgesFor(args: BadgeUserArgs): { start: ProfileBadge[]; end: ProfileBadge[] } {
  const start: ProfileBadge[] = [];
  const end: ProfileBadge[] = [];
  for (const b of badges) {
    try {
      if (typeof b.shouldShow === "function" && !b.shouldShow(args)) continue;
      const list = typeof b.getBadges === "function" ? b.getBadges(args) ?? [] : [b];
      for (const item of list) {
        const merged = { ...b, ...item };
        (merged.position === BadgePosition.START ? start : end).push(merged);
      }
    } catch (e) {
      phoenix.log.error("[badges] a badge failed:", String(e));
    }
  }
  return { start, end };
}

function ensureHook() {
  if (hook) return;
  const onResponse = phoenix.discord?.onResponse;
  if (typeof onResponse !== "function") return;
  hook = onResponse({ method: "GET", pathPrefix: "/users/", pathIncludes: "/profile" }, (res) => {
    if (res.status !== 200 || !badges.size) return;
    const userId = /^\/users\/(\d+)\/profile/.exec(res.path)?.[1];
    if (!userId) return;
    const body = res.json<Record<string, unknown>>();
    if (!body || typeof body !== "object") return;
    const guildId = /[?&]guild_id=(\d+)/.exec(res.path)?.[1];
    const { start, end } = badgesFor({ userId, guildId });
    const toAdd = (list: ProfileBadge[], offset: number) =>
      list.map((b, i) => toDiscordBadge(b, offset + i)).filter((b): b is Record<string, unknown> => !!b);
    const first = toAdd(start, 0);
    const last = toAdd(end, start.length);
    if (!first.length && !last.length) return;
    const existing = Array.isArray(body.badges) ? (body.badges as unknown[]) : [];
    return { body: { ...body, badges: [...first, ...existing, ...last] } };
  });
}

export function addProfileBadge(badge: ProfileBadge) {
  if (!badge || typeof badge !== "object") return;
  badges.add(badge);
  try {
    ensureHook();
  } catch (e) {
    phoenix.log.error("[badges] could not hook profiles:", String(e));
  }
}

export function removeProfileBadge(badge: ProfileBadge): boolean {
  const had = badges.delete(badge);
  if (!badges.size && hook) {
    hook();
    hook = undefined;
  }
  return had;
}

/** Equicord's internal badge list for a user (BadgeAPI's own patches call it). */
export function _getBadges(args: BadgeUserArgs): ProfileBadge[] {
  const { start, end } = badgesFor(args);
  return [...start, ...end];
}

export const DirectoryBadge = () => null;
