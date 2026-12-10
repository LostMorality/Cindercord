// SPDX-License-Identifier: GPL-3.0-or-later
// Discord's Alerts API for Equicord plugins, on phoenix.ui.choose.

interface AlertOptions {
  title?: unknown;
  body?: unknown;
  confirmText?: unknown;
  cancelText?: unknown;
  secondaryConfirmText?: unknown;
  onConfirm?: () => void;
  onCancel?: () => void;
  onConfirmSecondary?: () => void;
  onCloseCallback?: () => void;
}

const label = (v: unknown, fallback: string) => (typeof v === "string" && v.trim() ? v : fallback);

function alertCallback(what: string, fn: (() => void) | undefined) {
  if (typeof fn !== "function") return;
  try {
    const r = fn() as unknown;
    if (r && typeof (r as Promise<unknown>).then === "function") {
      (r as Promise<unknown>).then(undefined, (e) => phoenix.log.error(`[common] Alerts ${what} failed:`, String(e)));
    }
  } catch (e) {
    phoenix.log.error(`[common] Alerts ${what} failed:`, String(e));
  }
}

// Discord's Alerts.show: one dialog, its buttons call back the plugin. A plugin that waits on
// onConfirm/onCancel always hears one of them, also when the dialog fails or is dismissed.
export const Alerts = {
  show: (opts: AlertOptions = {}) => {
    const buttons: Array<() => void> = [];
    const names: string[] = [];
    names.push(label(opts.confirmText, "OK"));
    buttons.push(() => alertCallback("onConfirm", opts.onConfirm));
    if (opts.secondaryConfirmText !== undefined || typeof opts.onConfirmSecondary === "function") {
      names.push(label(opts.secondaryConfirmText, "Other"));
      buttons.push(() => alertCallback("onConfirmSecondary", opts.onConfirmSecondary));
    }
    if (opts.cancelText !== undefined || typeof opts.onCancel === "function") {
      names.push(label(opts.cancelText, "Cancel"));
      buttons.push(() => alertCallback("onCancel", opts.onCancel));
    }
    const cancel = () => alertCallback("onCancel", opts.onCancel);
    const close = () => alertCallback("onCloseCallback", opts.onCloseCallback);
    let shown: Promise<number>;
    try {
      shown = Promise.resolve(
        phoenix.ui.choose({ title: typeof opts.title === "string" ? opts.title : undefined, message: label(opts.body, " "), options: names }),
      );
    } catch (e) {
      shown = Promise.reject(e);
    }
    shown.then(
      (picked) => {
        (buttons[picked] ?? cancel)();
        close();
      },
      (e) => {
        phoenix.log.error("[common] Alerts.show could not open its dialog:", String(e));
        cancel();
        close();
      },
    );
  },
  close: () => {},
};
