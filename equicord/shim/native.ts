// SPDX-License-Identifier: GPL-3.0-or-later
// `VencordNative` as Equicord's own web build sees it (browser/VencordNativeStub.ts): no
// native side, so `pluginHelpers` is an empty object and `VencordNative.pluginHelpers.X` is
// undefined. Plugins check exactly that to pick their web fallback ("only supported on
// desktop", no zip preview, ...); with the catch-all stub there they would take the native
// branch and fail later for an unrelated reason. Every other namespace falls through to the
// catch-all stub, which logs once when used.

type Ns = Record<string | symbol, unknown>;

// The namespaces Equicord's web stub has.
const NAMESPACES = ["themes", "updater", "settings", "quickCss", "native", "csp", "pluginHelpers"];

export function makeVencordNative(stub: () => Ns): Ns {
  // native.openExternal: Equicord's web stub opens the link in a new tab; Phoenix opens it in
  // the default browser (phoenix.ui.openUrl, Desktop Phoenix only).
  const nativeNs: Ns = {
    openExternal: async (url: unknown) => {
      const open = (phoenix.ui as { openUrl?: (u: string) => void }).openUrl;
      if (typeof open !== "function") throw new Error("opening links needs Desktop Phoenix");
      open(String(url));
    },
  };
  const nativeView = new Proxy(nativeNs, {
    get: (t, key) => (key in t ? t[key] : typeof key === "symbol" || key === "then" ? undefined : (stub().native as Ns)?.[key]),
  });
  const own: Ns = { pluginHelpers: {}, native: nativeView };
  return new Proxy(own, {
    get(t, key) {
      if (key in t) return t[key];
      if (typeof key === "symbol" || key === "then") return undefined;
      return stub()[key];
    },
    has: (t, key) => key in t || (typeof key === "string" && NAMESPACES.includes(key)),
  });
}
