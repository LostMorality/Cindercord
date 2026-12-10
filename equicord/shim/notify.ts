// SPDX-License-Identifier: GPL-3.0-or-later
// @api/Notifications and @api/Notices on phoenix.ui.notify (PORT-PLAN 2.1 #9). A notification's
// rich body (React) is read as text; its `icon` (a profile picture) becomes the banner image,
// `permanent` keeps it until closed and `onClick` runs from the banner's Open button.

import { cssColor, resolve, toText } from "./render";

export interface NotificationData {
  title: string;
  body: string;
  richBody?: unknown;
  icon?: string;
  image?: string;
  onClick?(): void;
  onClose?(): void;
  color?: string;
  permanent?: boolean;
  noPersist?: boolean;
  dismissOnClick?: boolean;
}

function report(what: string, e: unknown) {
  phoenix.log.error(`[notifications] ${what}:`, e instanceof Error ? `${e.name}: ${e.message}` : String(e));
}

export async function showNotification(data: NotificationData): Promise<void> {
  if (!data || typeof data !== "object") return;
  let body = typeof data.body === "string" ? data.body : "";
  if (data.richBody) {
    try {
      body = toText(resolve(data.richBody)) || body;
    } catch { /* the plain body stays */ }
  }
  const image = [data.icon, data.image].find((u) => typeof u === "string" && /^https:\/\//.test(u));
  const accent = cssColor(data.color);
  try {
    phoenix.ui.notify({
      title: String(data.title ?? ""),
      ...(body ? { body: body.slice(0, 500) } : {}),
      ...(accent !== undefined ? { accent } : {}),
      ...(data.permanent ? { durationMs: 0 } : {}),
      ...(image ? { image } : {}),
      ...(typeof data.onClick === "function"
        ? {
            onPress: () => {
              try {
                data.onClick!();
              } catch (e) {
                report("onClick failed", e);
              }
            },
          }
        : {}),
    });
  } catch (e) {
    report("could not show a notification", e);
  }
}

export async function requestPermission() {
  return true;
}

export const Notifications = { showNotification, requestPermission };

// Notices: Equicord's bar at the top of the app. Phoenix shows each as a lasting notification.
export const VENCORD_NOTICE_TYPE = "VencordNotice";
export const NoticeColors = { DEFAULT: "default", NEUTRAL: "neutral", BRAND: "brand", WARNING: "warning", DANGER: "danger", INFO: "info" };
export const noticesQueue: unknown[] = [];
export let currentNotice: unknown = undefined;

interface NoticeOptions {
  message: unknown;
  buttonText?: string;
  onOkClick?: () => void;
  color?: string;
  id?: string;
}

export function showNotice(messageOrNotice: unknown, buttonText?: string, onOkClick?: () => void) {
  const n: NoticeOptions =
    messageOrNotice && typeof messageOrNotice === "object" && "message" in (messageOrNotice as object)
      ? (messageOrNotice as NoticeOptions)
      : { message: messageOrNotice, buttonText, onOkClick };
  const text = typeof n.message === "string" ? n.message : toText(resolve(n.message));
  currentNotice = n;
  try {
    phoenix.ui.notify({
      title: text.slice(0, 120) || "Notice",
      ...(n.buttonText ? { body: n.buttonText } : {}),
      durationMs: 0,
      ...(typeof n.onOkClick === "function" ? { onPress: () => n.onOkClick!() } : {}),
    });
  } catch (e) {
    report("could not show a notice", e);
  }
}
export function dismissNotice() {
  currentNotice = undefined;
}
export function popNotice() {
  currentNotice = undefined;
}
export function nextNotice() {}
export function _renderNotice() {
  return null;
}
