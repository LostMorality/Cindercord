// SPDX-License-Identifier: GPL-3.0-or-later
// @utils, @utils/misc and @utils/text as Equicord plugins import them. The pure helpers match
// Equicord's; the ones that need Discord's web client (dev lists, the Equicord guild, the DOM)
// answer the way they do for a user outside it.

export function makeRange(start: number, end: number, step = 1): number[] {
  const out: number[] = [];
  for (let i = start; i <= end; i += step) out.push(i);
  return out;
}

export function classes(...names: Array<string | false | undefined | null>): string {
  return names.filter(Boolean).join(" ");
}

export const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

export function identity<T>(v: T): T {
  return v;
}

// @utils/misc

export function isObject(obj: unknown): obj is object {
  return typeof obj === "object" && obj !== null && !Array.isArray(obj);
}

export function isObjectEmpty(obj: object): boolean {
  for (const k in obj) if (Object.hasOwn(obj, k)) return false;
  return true;
}

export function parseUrl(urlString: string): URL | null {
  try {
    return new URL(urlString);
  } catch {
    return null;
  }
}

// Phoenix has no DOM, so nothing is on screen.
export const checkIntersecting = (_el: unknown): boolean => false;

export const isPluginDev = (_id: string): boolean => false;
export const shouldShowContributorBadge = (_id: string): boolean => false;
export const isEquicordPluginDev = (_id: string): boolean => false;
export const shouldShowEquicordContributorBadge = (_id: string): boolean => false;
export const isAnyPluginDev = (_id: string): boolean => false;

export function pluralise(amount: number, singular: string, plural = singular + "s"): string {
  return amount === 1 ? `${amount} ${singular}` : `${amount} ${plural}`;
}
export const pluralize = pluralise;

export function interpolateIfDefined(strings: TemplateStringsArray, ...args: unknown[]): string {
  if (args.some((arg) => arg == null)) return "";
  return String.raw({ raw: strings }, ...args);
}

export function tryOrElse<T>(func: () => T, fallback: T): T {
  try {
    const res = func();
    return res instanceof Promise ? (res.catch(() => fallback) as T) : res;
  } catch {
    return fallback;
  }
}

export const isEquicordGuild = (_id: string | null | undefined, _isGuildId = false): boolean => false;
export const isSupportChannel = (_channelId: string | null | undefined, _includeVencord = false): boolean => false;
export const isKnownIssuesCategory = (_channelId: string | null | undefined, _includeVencord = false): boolean => false;
export const isEquicordSupport = (_userId: string | null | undefined): boolean => false;

export function removeFromArray<T>(arr: T[], predicate: (e: T) => boolean): void {
  const idx = arr.findIndex(predicate);
  if (idx !== -1) arr.splice(idx, 1);
}

interface AvatarUser {
  id: string;
  avatar?: string | null;
  discriminator?: string;
}

// Discord's CDN URLs, built the way its IconUtils does for a user's own avatar.
export function getUserAvatarUrl(user: AvatarUser, _guildId?: string, canAnimate?: boolean, size?: number): string {
  const query = size ? `?size=${size}` : "";
  if (user.avatar) {
    const ext = canAnimate && user.avatar.startsWith("a_") ? "gif" : "webp";
    return `https://cdn.discordapp.com/avatars/${user.id}/${user.avatar}.${ext}${query}`;
  }
  let index = 0;
  try {
    index = user.discriminator && user.discriminator !== "0"
      ? Number(user.discriminator) % 5
      : Number((BigInt(user.id) >> BigInt(22)) % BigInt(6));
  } catch {}
  return `https://cdn.discordapp.com/embed/avatars/${index}.png`;
}

export const loadLazyChunks = async (): Promise<void> => {};

// @utils/text

export const wordsFromCamel = (text: string): string[] =>
  text.split(/(?=[A-Z][a-z])|(?<=[a-z])(?=[A-Z])/).map((w) => (/^[A-Z]{2,}$/.test(w) ? w : w.toLowerCase()));
export const wordsFromSnake = (text: string): string[] => text.toLowerCase().split("_");
export const wordsFromKebab = (text: string): string[] => text.toLowerCase().split("-");
export const wordsFromPascal = (text: string): string[] => text.split(/(?=[A-Z])/).map((w) => w.toLowerCase());
export const wordsFromTitle = (text: string): string[] => text.toLowerCase().split(" ");

export const wordsToCamel = (words: string[]): string =>
  words.map((w, i) => (i ? w[0].toUpperCase() + w.slice(1) : w)).join("");
export const wordsToSnake = (words: string[]): string => words.join("_").toUpperCase();
export const wordsToKebab = (words: string[]): string => words.join("-").toLowerCase();
export const wordsToPascal = (words: string[]): string => words.map((w) => w[0].toUpperCase() + w.slice(1)).join("");
export const wordsToTitle = (words: string[]): string => words.map((w) => w[0].toUpperCase() + w.slice(1)).join(" ");

const UNITS = ["years", "months", "weeks", "days", "hours", "minutes", "seconds"] as const;
type Unit = (typeof UNITS)[number];

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
// moment's duration lengths: a year of 365 days, a month of 30.
const UNIT_MS: Record<Unit, number> = {
  years: 365 * DAY,
  months: 30 * DAY,
  weeks: 7 * DAY,
  days: DAY,
  hours: HOUR,
  minutes: MINUTE,
  seconds: SECOND,
};

function unitText(unit: Unit, isOne: boolean, short: boolean): string {
  if (!short) return isOne ? unit.slice(0, -1) : unit;
  return unit[0];
}

// As moment.duration(time, unit): days() is the day within the month and weeks() is
// floor(days() / 7), which Equicord's version then folds back into days.
function durationParts(ms: number): Record<Unit, number> {
  let rest = Math.round(Math.abs(ms));
  const out = {} as Record<Unit, number>;
  for (const unit of ["years", "months", "days", "hours", "minutes", "seconds"] as const) {
    out[unit] = Math.floor(rest / UNIT_MS[unit]);
    rest -= out[unit] * UNIT_MS[unit];
  }
  out.weeks = Math.floor(out.days / 7);
  return out;
}

export function formatDurationVerbose(time: number, unit: Unit, short = false): string {
  const parts = durationParts(time * UNIT_MS[unit]);
  let amounts = UNITS.map((u) => ({ amount: parts[u], unit: u }));

  let remove = 0;
  outer: for (let i = 0; i < amounts.length; i++) {
    if (amounts[i].amount === 0 || !(i + 1 < amounts.length)) continue;
    for (let v = i + 1; v < amounts.length; v++) {
      if (amounts[v].amount !== 0) continue outer;
    }
    remove = amounts.length - (i + 1);
  }
  amounts = remove === 0 ? amounts : amounts.slice(0, -remove);

  const daysAt = amounts.findIndex((a) => a.unit === "days");
  if (daysAt !== -1) {
    const days = amounts[daysAt];
    const mod = days.amount % 7;
    if (mod === 0) amounts.splice(daysAt, 1);
    else days.amount = mod;
  }

  let res = "";
  while (amounts.length) {
    const { amount, unit: u } = amounts.shift()!;
    if (res.length) res += amounts.length ? ", " : " and ";
    if (amount > 0 || res.length) res += `${amount} ${unitText(u, amount === 1, short)}`;
  }
  return res.length ? res : `0 ${unitText(unit, false, short)}`;
}

export function formatDuration(ms: number, human = false): string {
  const days = Math.floor(ms / DAY);
  const hours = Math.floor((ms % DAY) / HOUR);
  const minutes = Math.floor((ms % HOUR) / MINUTE);
  const seconds = Math.floor((ms % MINUTE) / 1000);

  const pad = (n: number) => (human ? n : n.toString().padStart(2, "0"));
  const unit = (s: string) => (human ? s : "");

  const showDays = days !== 0;
  const showHours = showDays || hours !== 0;
  const showMinutes = showHours || minutes !== 0 || !human;

  const duration = [
    showHours && `${pad(hours)}${unit("h")}`,
    showMinutes && `${pad(minutes)}${unit("m")}`,
    `${pad(seconds)}${unit("s")}`,
  ]
    .filter(Boolean)
    .join(human ? " " : ":");

  return (showDays ? `${days}d ` : "") + duration;
}

export function formatDurationMs(ms: number, human = false, seconds = true): string {
  const format = (n: number) => (human ? n : n.toString().padStart(2, "0"));
  const unit = (s: string) => (human ? s : "");
  const delim = human ? " " : ":";

  const d = Math.floor(ms / 86400000);
  const h = Math.floor((ms % 86400000) / 3600000);
  const m = Math.floor(((ms % 86400000) % 3600000) / 60000);
  const s = Math.floor((((ms % 86400000) % 3600000) % 60000) / 1000);

  let res = "";
  if (d) res += `${d}${unit("d")}${delim}`;
  if (h || res || !seconds) res += `${format(h)}${unit("h")}${delim}`;
  if (m || res || !human || !seconds) res += `${format(m)}${unit("m")}`;
  if (seconds && (m || res || !human)) res += `${delim}`;
  if (seconds) res += `${format(s)}${unit("s")}`;
  return res;
}

export function humanFriendlyJoin<T>(elements: T[], mapper: (e: T) => string = (e) => String(e)): string {
  const { length } = elements;
  if (length === 0) return "";
  if (length === 1) return mapper(elements[0]);
  let s = "";
  for (let i = 0; i < length; i++) {
    s += mapper(elements[i]);
    if (length - i > 2) s += ", ";
    else if (length - i > 1) s += " and ";
  }
  return s;
}

export function makeCodeblock(text: string, language?: string): string {
  const chars = "```";
  return `${chars}${language || ""}\n${text.replaceAll("```", "\\`\\`\\`")}\n${chars}`;
}

export function stripIndent(strings: TemplateStringsArray, ...values: unknown[]): string {
  const string = String.raw({ raw: strings }, ...values);
  const match = string.match(/^[ \t]*(?=\S)/gm);
  if (!match) return string.trim();
  const minIndent = match.reduce((r, a) => Math.min(r, a.length), Infinity);
  return string.replace(new RegExp(`^[ \\t]{${minIndent}}`, "gm"), "").trim();
}

export const ZWSP = "​";
export function toInlineCode(s: string): string {
  return "``" + ZWSP + s.replaceAll("`", ZWSP + "`" + ZWSP) + ZWSP + "``";
}

export const escapeRegExp: (s: string) => string =
  (RegExp as unknown as { escape?: (s: string) => string }).escape ??
  ((s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));

// @utils/react: Equicord's hook helpers, over the shim's React (hooks.ts keeps their state).
import { useEffect as useEffectR, useReducer as useReducerR, useRef as useRefR, useState as useStateR } from "./react";
import { FluxDispatcher as FluxR } from "./flux";

export const NoopComponent = () => null;

export function useForceUpdater(withDep?: true): unknown {
  const r = useReducerR((x: number) => x + 1, 0);
  return withDep ? r : r[1];
}

interface AwaiterOpts<T> {
  fallbackValue: T;
  deps?: unknown[];
  onError?(e: unknown): void;
  onSuccess?(value: T): void;
}
type AwaiterRes<T> = [T, unknown, boolean];

export function useAwaiter<T>(factory: () => Promise<T>, opts?: Partial<AwaiterOpts<T | null>>): AwaiterRes<T | null> {
  const o = { fallbackValue: null, deps: [], ...(opts ?? {}) } as AwaiterOpts<T | null>;
  const [state, setState] = useStateR<{ value: T | null; error: unknown; pending: boolean }>({ value: o.fallbackValue, error: null, pending: true });
  useEffectR(() => {
    let alive = true;
    if (!state.pending) setState({ ...state, pending: true });
    factory().then(
      (value) => {
        if (!alive) return;
        setState({ value, error: null, pending: false });
        o.onSuccess?.(value);
      },
      (error) => {
        if (!alive) return;
        setState({ value: null, error, pending: false });
        o.onError?.(error);
      },
    );
    return () => void (alive = false);
  }, o.deps);
  return [state.value, state.error, state.pending];
}

export function useTimer({ interval = 1000, deps = [] }: { interval?: number; deps?: unknown[] }) {
  const [time, setTime] = useStateR(0);
  const start = useRefR(Date.now());
  useEffectR(() => {
    start.current = Date.now();
    const id = setInterval(() => setTime(Date.now() - start.current), interval);
    return () => {
      setTime(0);
      clearInterval(id);
    };
  }, deps);
  return time;
}

export function useFixedTimer({ interval = 1000, initialTime = Date.now() }: { interval?: number; initialTime?: number }) {
  const [time, setTime] = useStateR(Date.now() - initialTime);
  useEffectR(() => {
    const id = setInterval(() => setTime(Date.now() - initialTime), interval);
    return () => clearInterval(id);
  }, [initialTime]);
  return time;
}

export function useCleanupEffect(effect: () => void, deps?: unknown[]) {
  useEffectR(() => effect, deps);
}

export function useFluxSubscription(event: string, cb: (...args: unknown[]) => void) {
  useEffectR(() => {
    FluxR.subscribe(event, cb as never);
    return () => FluxR.unsubscribe(event, cb as never);
  }, [event, cb]);
}

export function LazyComponent<T>(factory: () => T): T {
  let cached: T | undefined;
  const get = () => (cached ??= factory());
  return function (props: unknown) {
    const C = get() as unknown as (p: unknown) => unknown;
    return typeof C === "function" ? C(props) : null;
  } as unknown as T;
}
