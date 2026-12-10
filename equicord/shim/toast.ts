// SPDX-License-Identifier: GPL-3.0-or-later
// showToast / Toasts -> phoenix.ui.toast

export const Toasts = {
  Type: { MESSAGE: 0, SUCCESS: 1, FAILURE: 2, CUSTOM: 3 },
  Position: { TOP: 0, BOTTOM: 1 },
  genId: () => Math.random().toString(36).slice(2),
  show(opts: { message?: unknown }) {
    phoenix.ui.toast(toastText(opts?.message));
  },
  pop() {},
};

function toastText(m: unknown): string {
  if (typeof m === "string") return m;
  if (m && typeof m === "object" && typeof (m as { text?: unknown }).text === "string") return (m as { text: string }).text;
  if (m && typeof m === "object" && typeof (m as { message?: unknown }).message === "string") return (m as { message: string }).message;
  return m === undefined || m === null ? "" : String(m);
}

export function showToast(message: unknown, _type?: number, _opts?: unknown) {
  phoenix.ui.toast(toastText(message));
}

export default { Toasts, showToast };
